# 6. File dialogs, autosave and crash recovery

- Status: accepted
- Date: 2026-12-17

## Context

v0.1 needs new/open/save/save-as, autosave and crash recovery on three platforms.

## Decision

- **The UI never touches the file system.** `nomus-ui` raises a `FileRequest`; the binary
  shows dialogs, performs I/O and reports back (`replace_project`, `mark_saved`, `notify`).
- **Native dialogs via `rfd`** (MIT), default features: XDG desktop portal on Linux (no
  GTK dependency), native dialogs on Windows and macOS.
- **Per-user data directory via `directories`** (MIT OR Apache-2.0).
- **Atomic saves**: write `<file>.tmp`, `fsync`, rename over the target.
- **Autosave** to `<data dir>/autosave.nomus` at most every 30 s while there are unsaved
  edits.
- **Crash detection**: `session.lock` is created at startup and removed, together with the
  autosave, on clean exit. A lock found at startup means the previous session crashed; the
  autosave is offered back in a banner (Restore / Discard). It is first copied to
  `recovered.nomus`, which stays until the user answers.
- **Takes**: the WAV header is updated every second while recording, and `take.txt` names
  the running take, so a crash loses at most the last second and the take is offered back.
- **Unsaved changes**: the question before closing, New, Open or restarting is drawn by
  `nomus-ui` (`ask_unsaved`), not by `rfd`, whose message boxes need extra tools on Linux
  and do not follow the interface language. When the system ends Nomus without letting it
  ask, the lock and a fresh autosave stay, so the next start offers the work back.
- Projects use the `.nomus` extension (RON content, ADR 0004).

## Consequences

Dialogs block the UI thread while open; audio keeps running on its own thread. A second
simultaneously running instance would see the first one's lock as a crash; single-instance
handling can come with settings.
