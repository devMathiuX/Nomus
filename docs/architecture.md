# Nomus architecture

```
                 ┌────────────┐   Command    ┌─────────────┐
   input ──────▶ │  nomus-ui  │ ───────────▶ │ nomus-core  │  project model + undo/redo
                 └────────────┘              └──────┬──────┘
                       ▲                            │ compile (off the audio thread)
          meters,      │                            ▼
          playhead     │                     ┌─────────────┐
          (rtrb)       │      rtrb queue     │ render plan │  immutable, preallocated
                 ┌─────┴──────┐ ◀─────────── └─────────────┘
                 │nomus-engine│  swap in; old plan returned for deallocation
                 └─────┬──────┘
                       │ uses
                 ┌─────▼──────┐    ┌──────────────┐
                 │ nomus-dsp  │    │ nomus-plugins │ (CLAP, VST3)
                 └────────────┘    └──────────────┘
                       │
                 ┌─────▼──────┐    ┌──────────────┐
                 │  nomus-io  │    │ nomus-project │ RON files, format versions, migrations
                 └────────────┘    └──────────────┘
                 cpal / midir / symphonia / hound
```

## Crates

| Crate | Responsibility | Depends on |
|---|---|---|
| `nomus-core` | Pure data model (project, channels, patterns, steps), `Command` with exact inverses, `History` | serde, thiserror |
| `nomus-project` | RON serialization with `format_version`, migrations, validation of untrusted files | core |
| `nomus-engine` | Real-time transport, scheduler, mixing, metering; render plan; offline render (ADR 0005) | core, dsp |
| `nomus-dsp` | Built-in instruments and effects, DSP primitives; allocation-free after construction | — |
| `nomus-plugins` | CLAP hosting via `clack`, VST3 hosting via `vst3` | engine |
| `nomus-io` | Audio output stream (cpal), MIDI input (midir), sample decode (symphonia), resampling (rubato), WAV export (hound) | engine |
| `nomus-ui` | Theme, brand mark, widgets, panels (egui); compiles render plans and talks to the engine through its queue handle | core, engine |
| `nomus-app` | The `nomus` binary: wiring, settings, windowing (eframe + wgpu) | all |
| `xtask` | Build tasks: brand assets, packaging, benchmark comparison | — |

## Data flow

1. The UI turns a gesture into a `nomus_core::Command` and applies it through `History`.
   Applying a command returns its exact inverse, which is pushed on the undo stack.
2. When `History::revision()` changes, the app compiles a new **render plan** from the
   project, off the audio thread.
3. The plan is pushed to the engine through a lock-free `rtrb` queue. The engine swaps it
   in at the start of the next block and pushes the previous plan back so it is freed on
   a non-real-time thread.
4. The engine reports playhead position and meter levels through separate queues; the UI
   reads them when it repaints (throttled to ≤ 60 Hz while playing).
5. Offline export runs the same engine code path faster than real time, so exports match
   playback bit-for-bit.

## UI repaint policy

The UI never redraws continuously. It repaints on input, and while playing it schedules
the next repaint for the next sixteenth-note boundary (or meter tick), so an idle window
costs ~0 % CPU.
