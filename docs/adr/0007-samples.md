# 7. Sample loading and sharing with the audio thread

- Status: accepted
- Date: 2026-12-17

## Context

The sampler and the browser preview need decoded audio on the audio thread. Decoding and
resampling allocate and do I/O, and a large buffer freed on the audio thread can take
milliseconds. Samples come in many formats and sample rates.

## Decision

- **Decode** with `symphonia` (WAV, AIFF, FLAC, Ogg Vorbis, MP3 enabled; only the
  features we use, to keep the binary small). Corrupt packets are skipped, like other
  players do. Files are capped at `MAX_SAMPLE_SECONDS` (10 min) so a stray long file cannot
  exhaust memory. More than two channels keep the first two; mono is duplicated.
- **Resample once at load** to the engine rate with `rubato`'s FFT resampler, so playback
  is a plain index walk with no per-sample interpolation cost.
- **Share by `Arc<SampleData>`.** Render plans and the preview command carry `Arc`s. The
  audio thread only clones (an atomic increment) or drops references. The UI keeps every
  loaded sample in a cache for the whole session, so the audio thread never drops the
  last reference and never frees a buffer. Tests run sampler playback, plan swaps and
  previews under `assert_no_alloc`.
- **Loading happens off the audio thread**, in `nomus-io::load_sample`. The UI crate does
  not depend on `nomus-io`; the app injects the loader (`SampleBackend`). Loading is
  synchronous on the UI thread for v0.1 (one-shots decode in milliseconds); moving it to
  a worker thread is follow-up work.
- **Browser listing.** The browser reads folder listings with `std::fs::read_dir` on the
  UI thread, only when the folder changes (never per frame), capped at 2 000 entries. It
  starts in the user's music folder, or home when there is none.
- **One-shot playback** at the sample's own pitch for v0.1. A retrigger crossfades the
  previous hit out over 64 frames to avoid clicks. Pitch, looping and start/end points are
  v0.2 work.

## Consequences

- Memory grows with every distinct sample used in a session; acceptable for v0.1. A later
  change can evict samples once no plan references them, freeing them on the UI thread.
- Changing the device sample rate requires reloading samples.
