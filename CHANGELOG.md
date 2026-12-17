# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Cargo workspace with `nomus-core`, `-engine`, `-dsp`, `-plugins`, `-io`, `-project`,
  `-ui`, `-app` and `xtask`.
- Project model with invertible commands and unlimited undo/redo.
- Versioned RON project format with validation.
- "Nomus Night" and "Nomus Paper" themes, embedded Space Grotesk / JetBrains Mono.
- Step-grid "N" logo mark with beat animation, wordmark, lockup and app icons.
- Main window: top bar with transport, BPM and time display; browser panel; Channel Rack
  step grid with mute/solo, volume and pan knobs.
- CI on Linux, Windows and macOS with a binary size budget and cargo-deny license policy.
- Real-time audio engine: immutable render plans swapped lock-free, sample-accurate step
  scheduling with swing, constant-power pan, master peak metering, FTZ/DAZ, offline render.
- Built-in drum synth (kick, snare, hat) and a minimal two-oscillator synth voice.
- Audio output through the default device; the Channel Rack now plays, steps audition
  when clicked, and the top bar shows DSP load and a master peak meter.
- Criterion benchmark of the engine process loop, compared against `main` in CI.
