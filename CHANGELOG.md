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
