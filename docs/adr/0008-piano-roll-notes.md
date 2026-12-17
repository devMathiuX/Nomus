# 8. Piano-roll notes: resolution, storage and scheduling

- Status: accepted
- Date: 2026-12-17

## Context

The Piano Roll needs notes with free start and length on any key, alongside the step
sequencer, without breaking the real-time rules or sample accuracy.

## Decision

- **Resolution.** 24 ticks per sixteenth-note step (96 PPQ, `TICKS_PER_STEP`). Fine
  enough for triplets (8 ticks) and 1/4-step snaps, and small enough that one tick at
  999 BPM is still many samples long.
- **Storage.** `Pattern::notes` holds one `NoteRow` per channel, sorted by channel id;
  notes inside a row are kept canonical (sorted by start then key, lengths ≥ 1, velocity
  1–127, no two notes with the same start and key). The only edit is
  `Command::SetNotes`, which replaces a channel's whole row and returns the previous row
  as its inverse; `RemoveChannel` / `AddChannel` carry notes like step rows.
  Format version 3; `notes` defaults to empty, so v2 files parse unchanged.
- **Editing gestures** preview by applying `SetNotes` directly and commit one history
  entry on release (the same model as knobs), so a whole drag is one undo step.
- **Scheduling.** The engine walks ticks alongside steps: after each sample's step check
  it fires every tick the position has crossed. Each channel keeps a cursor into its
  sorted note list; cursors reset on loop wrap and are re-seeked with a binary search
  after a plan swap. No allocation, one comparison per sample in the common case.
  Note gates are `length × samples_per_tick`. Swing applies to steps only.
- Drums and the one-shot sampler ignore the key for v0.1; pitching samples is v0.2 work.

## Consequences

- Steps and notes on the same channel both play, like layering two patterns.
- Very dense note rows are still cheap: work per tick is proportional to the notes that
  start on it.
