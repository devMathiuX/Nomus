# 9. Playlist playback by flattening the song into one render plan

- Status: accepted
- Date: 2026-12-17

## Context

The Playlist arranges pattern clips (looped to fill the clip) and audio clips on
tracks. The engine already plays one pattern sample-accurately, loops it, swaps plans
lock-free and is covered by no-alloc tests.

## Decision

- `RenderPlan::compile_song` unrolls the arrangement on the UI thread into a single flat
  plan: each channel gets one step list and one note list covering the loop region (or
  the whole song, rounded up to a bar). Overlapping clips on a channel merge (louder step
  wins); notes are cut at their clip's end. Each audio clip becomes an extra one-shot
  sampler channel triggered at the clip start, up to `MAX_CHANNELS`.
- The engine is unchanged: a song plays and loops exactly like a long pattern, so every
  existing timing and real-time guarantee carries over, and WAV export renders songs
  through the same path.
- Song length is capped at `MAX_SONG_STEPS` (65 535 steps, 4 095 bars of 4/4).
- Clips whose pattern was removed stay in the list but are hidden and silent, so undoing
  the removal brings them back; the loader drops them.
- Format version 4 adds `Project::playlist`, which defaults to empty for older files.

## Consequences

- Plan size grows with song length × channels (a 256-bar song with 32 channels is about
  0.5 MB), compiled only when the project changes.
- Per-track mute, automation and clip-level gain need the plan to carry track data; they
  are later work.
- Audio clips play their whole file; cutting at the clip end and time-stretching are
  later work.
