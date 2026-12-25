//! The audio-thread half of a VST3 plugin.

use ::vst3::Steinberg::Vst::ProcessContext_::StatesAndFlags_;
use ::vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, Event, Event_::EventTypes_, IAudioProcessor,
    IAudioProcessorTrait, IEventList, IParameterChanges, NoteOffEvent, NoteOnEvent, ProcessContext,
    ProcessData, ProcessModes_, SymbolicSampleSizes_,
};
use ::vst3::Steinberg::kResultOk;
use ::vst3::{ComPtr, ComWrapper};

use super::com::{EventList, ParamChanges};
use crate::{MAX_BLOCK, NoteEvent, ParamChange, Transport};

/// Events buffered per block.
pub(crate) const MAX_EVENTS: usize = 512;
/// Parameters that can change in one block.
pub(crate) const MAX_PARAM_QUEUES: usize = 128;

/// The audio buffers of one bus: sample storage plus the pointer table VST3 reads.
struct Bus {
    samples: Vec<Vec<f32>>,
    pointers: Vec<*mut f32>,
}

impl Bus {
    fn new(channels: usize) -> Self {
        let mut samples: Vec<Vec<f32>> = (0..channels).map(|_| vec![0.0; MAX_BLOCK]).collect();
        let pointers = samples.iter_mut().map(Vec::as_mut_ptr).collect();
        Self { samples, pointers }
    }
}

/// The audio-thread half of a [`super::Vst3Plugin`]. Create it with
/// [`super::Vst3Plugin::activate`] and hand it back to
/// [`super::Vst3Plugin::deactivate`] once the audio thread is done with it.
pub struct Vst3Processor {
    pub(crate) processor: ComPtr<IAudioProcessor>,
    pub(crate) processing: bool,
    inputs: Vec<Bus>,
    outputs: Vec<Bus>,
    in_bufs: Vec<AudioBusBuffers>,
    out_bufs: Vec<AudioBusBuffers>,
    events: ComWrapper<EventList>,
    events_ptr: ComPtr<IEventList>,
    in_changes: ComWrapper<ParamChanges>,
    in_changes_ptr: ComPtr<IParameterChanges>,
    out_changes: ComWrapper<ParamChanges>,
    out_changes_ptr: ComPtr<IParameterChanges>,
    context: ProcessContext,
    /// Parameter edits made in the plugin's editor.
    edits: rtrb::Consumer<(u32, f64)>,
    /// Parameter values to show in the editor (automation, plugin output).
    feedback: rtrb::Producer<(u32, f64)>,
}

// SAFETY: the raw pointers point into buffers this struct owns; the COM objects are
// only used by the thread that currently owns the processor.
unsafe impl Send for Vst3Processor {}

impl std::fmt::Debug for Vst3Processor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vst3Processor").finish_non_exhaustive()
    }
}

impl Vst3Processor {
    pub(crate) fn new(
        processor: ComPtr<IAudioProcessor>,
        input_channels: &[usize],
        output_channels: &[usize],
        sample_rate: f64,
        edits: rtrb::Consumer<(u32, f64)>,
        feedback: rtrb::Producer<(u32, f64)>,
    ) -> Self {
        let mut inputs: Vec<Bus> = input_channels.iter().map(|&c| Bus::new(c)).collect();
        let mut outputs: Vec<Bus> = output_channels.iter().map(|&c| Bus::new(c)).collect();
        let table = |buses: &mut Vec<Bus>| -> Vec<AudioBusBuffers> {
            buses
                .iter_mut()
                .map(|b| AudioBusBuffers {
                    numChannels: b.pointers.len() as i32,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: b.pointers.as_mut_ptr(),
                    },
                })
                .collect()
        };
        let in_bufs = table(&mut inputs);
        let out_bufs = table(&mut outputs);
        let events = EventList::new(MAX_EVENTS);
        let in_changes = ParamChanges::new(MAX_PARAM_QUEUES);
        let out_changes = ParamChanges::new(MAX_PARAM_QUEUES);
        // SAFETY: an all-zero ProcessContext is a valid "nothing known" context.
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.sampleRate = sample_rate;
        let mut out = Self {
            processor,
            processing: false,
            inputs,
            outputs,
            in_bufs,
            out_bufs,
            events_ptr: events.to_com_ptr().expect("event list"),
            events,
            in_changes_ptr: in_changes.to_com_ptr().expect("parameter changes"),
            in_changes,
            out_changes_ptr: out_changes.to_com_ptr().expect("parameter changes"),
            out_changes,
            context,
            edits,
            feedback,
        };
        out.set_transport(&Transport::default());
        out
    }

    /// Tells the plugin where the song is at the start of the next block.
    pub fn set_transport(&mut self, t: &Transport) {
        let c = &mut self.context;
        c.tempo = t.tempo;
        c.timeSigNumerator = i32::from(t.beats_per_bar.max(1));
        c.timeSigDenominator = i32::from(t.beat_unit.max(1));
        c.projectTimeSamples = (t.seconds() * c.sampleRate).round() as i64;
        c.projectTimeMusic = t.beats;
        c.barPositionMusic = t.bar().1;
        let mut state = StatesAndFlags_::kTempoValid
            | StatesAndFlags_::kTimeSigValid
            | StatesAndFlags_::kProjectTimeMusicValid
            | StatesAndFlags_::kBarPositionValid
            | StatesAndFlags_::kContTimeValid;
        if t.playing {
            state |= StatesAndFlags_::kPlaying;
        }
        c.state = state as u32;
    }

    /// Processes one stereo block in place, like [`crate::ClapProcessor::process_with`]:
    /// `left`/`right` hold the input and receive the output, `notes` and `params` are
    /// sorted by frame, and parameter values are normalized (`0.0..=1.0`). Real-time
    /// safe. A plugin that fails leaves the block silent.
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
            let events = self.events.events();
            events.clear();
            while let Some(e) = notes.get(next_note).filter(|e| (e.frame as usize) < end) {
                if events.len() < events.capacity() {
                    events.push(note_event(
                        (e.frame as usize).saturating_sub(start) as i32,
                        e.key,
                        e.velocity,
                    ));
                }
                next_note += 1;
            }
            self.in_changes.clear();
            while let Ok((id, value)) = self.edits.pop() {
                self.in_changes.push(id, 0, value);
            }
            while let Some(p) = params.get(next_param).filter(|p| (p.frame as usize) < end) {
                let offset = (p.frame as usize).saturating_sub(start) as i32;
                let value = p.value.clamp(0.0, 1.0);
                self.in_changes.push(p.id, offset, value);
                let _ = self.feedback.push((p.id, value));
                next_param += 1;
            }
            if !self.run(&mut left[start..end], &mut right[start..end]) {
                left[start..end].fill(0.0);
                right[start..end].fill(0.0);
            }
            start = end;
        }
    }

    fn run(&mut self, left: &mut [f32], right: &mut [f32]) -> bool {
        let n = left.len();
        if !self.processing {
            // SAFETY: called on the audio thread before the first process call.
            unsafe { self.processor.setProcessing(1) };
            self.processing = true;
        }
        for (b, bus) in self.inputs.iter_mut().enumerate() {
            let channels = bus.samples.len();
            for (c, s) in bus.samples.iter_mut().enumerate() {
                let s = &mut s[..n];
                match (b, channels, c) {
                    (0, 1, 0) => {
                        for ((o, l), r) in s.iter_mut().zip(&*left).zip(&*right) {
                            *o = 0.5 * (l + r);
                        }
                    }
                    (0, _, 0) => s.copy_from_slice(left),
                    (0, _, 1) => s.copy_from_slice(right),
                    _ => s.fill(0.0),
                }
            }
        }
        for bus in &mut self.outputs {
            for s in &mut bus.samples {
                s[..n].fill(0.0);
            }
        }
        for b in self.in_bufs.iter_mut().chain(self.out_bufs.iter_mut()) {
            b.silenceFlags = 0;
        }
        self.out_changes.clear();
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: n as i32,
            numInputs: self.in_bufs.len() as i32,
            numOutputs: self.out_bufs.len() as i32,
            inputs: self.in_bufs.as_mut_ptr(),
            outputs: self.out_bufs.as_mut_ptr(),
            inputParameterChanges: self.in_changes_ptr.as_ptr(),
            outputParameterChanges: self.out_changes_ptr.as_ptr(),
            inputEvents: self.events_ptr.as_ptr(),
            outputEvents: std::ptr::null_mut(),
            processContext: &raw mut self.context,
        };
        // SAFETY: every pointer in `data` points at buffers and objects this struct owns
        // and keeps alive for the call.
        let result = unsafe { self.processor.process(&raw mut data) };
        self.context.continousTimeSamples += n as i64;
        let feedback = &mut self.feedback;
        self.out_changes.for_each_last(|id, v| {
            let _ = feedback.push((id, v));
        });
        if result != kResultOk {
            return false;
        }
        let Some(out) = self.outputs.first() else {
            return false;
        };
        match out.samples.as_slice() {
            [] => return false,
            [mono] => {
                left.copy_from_slice(&mono[..n]);
                right.copy_from_slice(&mono[..n]);
            }
            [l, r, ..] => {
                left.copy_from_slice(&l[..n]);
                right.copy_from_slice(&r[..n]);
            }
        }
        true
    }
}

fn note_event(offset: i32, key: u8, velocity: f32) -> Event {
    // SAFETY: Event is plain data; all-zero is valid before the fields are set.
    let mut e: Event = unsafe { std::mem::zeroed() };
    e.busIndex = 0;
    e.sampleOffset = offset;
    let pitch = i16::from(key.min(127));
    if velocity > 0.0 {
        e.r#type = EventTypes_::kNoteOnEvent as u16;
        e.__field0.noteOn = NoteOnEvent {
            channel: 0,
            pitch,
            tuning: 0.0,
            velocity,
            length: 0,
            noteId: -1,
        };
    } else {
        e.r#type = EventTypes_::kNoteOffEvent as u16;
        e.__field0.noteOff = NoteOffEvent {
            channel: 0,
            pitch,
            velocity: 0.0,
            noteId: -1,
            tuning: 0.0,
        };
    }
    e
}
