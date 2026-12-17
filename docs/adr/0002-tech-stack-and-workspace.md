# 2. Tech stack and workspace layout

- Status: accepted
- Date: 2026-12-17

## Context

Nomus must never glitch audio, be ultra-light (sub-second start, ~0 % idle CPU, < 25 MB
binary) and run on Windows, macOS and Linux.

## Decision

- Rust stable, edition 2024, toolchain pinned in `rust-toolchain.toml` (1.97.0);
  `rust-version` (MSRV) = 1.97.
- GUI: egui + eframe on the wgpu backend, with eframe's default features trimmed to
  `wgpu`, `x11`, `wayland`, `accesskit`, `clipboard`. egui's bundled fonts are **not**
  compiled in: we embed only subset Space Grotesk (Regular, Bold) and JetBrains Mono
  (Regular), and draw transport glyphs as shapes. This saves binary size and keeps the
  brand typography consistent.
- Audio I/O cpal, MIDI midir, CLAP hosting via clack, decode symphonia, WAV hound,
  resampling rubato, real-time queues rtrb, project files RON via serde.
- Workspace of focused crates (`nomus-core`, `-engine`, `-dsp`, `-plugins`, `-io`,
  `-project`, `-ui`, `-app`) plus `xtask`. See `docs/architecture.md`.
- Release profile: fat LTO, one codegen unit, `panic = "abort"`, stripped.
- Dependencies of the workspace's dev-time tooling (`xtask`: resvg, skrifa, ico, icns)
  never reach the shipped binary; `xtask` is excluded from `default-members`.

## Consequences

Each crate can be tested in isolation; `nomus-core` stays UI- and audio-agnostic.
Substituting any stack component requires a new ADR.
