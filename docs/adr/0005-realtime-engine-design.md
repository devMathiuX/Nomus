# 5. Real-time engine design

- Status: accepted
- Date: 2026-12-17

## Context

The audio thread must never allocate, lock, do I/O or panic (CONTRIBUTING, "Real-time
rules"), yet the project changes constantly while playing.

## Decision

- **Render plan.** The UI compiles an immutable `RenderPlan` (tempo, swing, per-channel
  voice kind, pan-law gains, per-step velocities) from the core model whenever the
  history revision, the current pattern or a live knob preview changes.
- **Pointer swap with deferred free.** Plans travel to the audio thread as
  `Box<RenderPlan>` through an `rtrb` SPSC queue. The engine swaps the box in and pushes
  the previous one onto a second "garbage" queue; the UI thread frees it. The engine only
  pops a command while the garbage queue has room, so it never has to drop a plan itself.
  This replaces `basedrop` with two small queues and no extra dependency.
- **Preallocation.** `Engine::new` allocates all queues and `MAX_CHANNELS` (128) voice
  slots. Voice slots change kind in place (plain stack values, no heap).
- **Scheduling.** Position is tracked in sixteenth-note steps as `f64`; each sample
  advances it by `bpm / 60 × 4 / sample_rate`. A step fires on the exact sample where the
  position crosses its trigger point (odd steps delayed by `swing × ½` step), so timing is
  sample-accurate and independent of the device block size. Offline render produces
  identical output for any block size (tested).
- **Events back to the UI** (position, master peaks) are pushed once per block and dropped
  if the UI is not draining; the audio thread never waits.
- **Denormals.** `DenormalGuard` sets FTZ/DAZ (x86-64 MXCSR) or FZ (AArch64 FPCR) on the
  audio thread and restores the previous mode on drop.
- **Verification.** Tests run the process loop under `assert_no_alloc`'s allocator,
  including a plan swap and an audition mid-playback; any allocation aborts the test.
  A criterion benchmark tracks the process loop; CI fails on > 10 % regression vs `main`.
- **Built-in instruments for now are plain Rust DSP structs** in `nomus-dsp` (drum synth,
  a minimal two-saw synth). `nih-plug` is only distributed from git, which `cargo deny`'s
  source policy would have to allow; wrapping the built-ins as standalone CLAP plugins via
  nih-plug is deferred to a later ADR, and the DSP structs are written so they can be
  wrapped without change.
- **Audio output** uses cpal's default output device and default buffer size, f32
  samples, rendering in chunks of up to 1024 frames from preallocated scratch buffers.
  Callback load (time used / time available) is published through an `AtomicU32` for the
  DSP meter.

## Consequences

Any new per-block data must live in the plan or in preallocated engine state. Device and
buffer-size selection (and ASIO behind a feature flag) come with the settings UI.
