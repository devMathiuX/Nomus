# Roadmap

Milestones ship as tagged releases; a milestone starts only after the previous one ships.

## Foundation

- [x] Cargo workspace, toolchain pin, release profile
- [x] CI on Linux, Windows, macOS (fmt, clippy, tests, cargo-deny, release build + size budget)
- [x] Benchmark comparison in CI (criterion, fail on > 10 % regression)
- [x] Real-time engine: render plan swap, sample-accurate steps, swing, no-alloc tests
- [x] Audio output through cpal (default device)
- [x] Brand assets: logo mark, wordmark, lockup, app icons (`cargo xtask brand`)
- [x] Theme ("Nomus Night", "Nomus Paper"), embedded fonts, animated logo mark
- [x] Core model with invertible commands and unlimited undo/redo
- [x] Versioned RON project format with validation and snapshot tests
- [x] Release workflow (zip, dmg, AppImage/tar.gz); MSI installer tracked for v0.2

## v0.1 "First Beat" (released as v0.1.0)

- [x] Channel Rack / step sequencer (grid, per-step velocity, swing, mute/solo, volume/pan, extendable step count)
- [x] Built-in instruments: sampler (one-shot), 2-osc subtractive synth, drum synth
- [x] Patterns: create, clone, rename, colour, delete
- [x] Piano Roll: draw, select, move, resize, delete, snap, velocity lane, quantize
- [x] Playlist: patterns and audio clips on tracks, loop region, zoom/scroll
- [x] Mixer: inserts with volume, pan, mute/solo, peak meters, 4 FX slots, master
- [x] Built-in effects: 3-band EQ, compressor, delay, reverb, master limiter
- [x] Transport: play/stop/record-arm (MIDI note recording), BPM, time signature, metronome
- [x] Browser: sample files with preview
- [x] Project: new/open/save/save-as, autosave, crash recovery
- [x] Export: WAV 16/24/32-bit float stereo mixdown
- [x] MIDI keyboard input to the selected channel

## v0.2 "Open Door"

- [ ] CLAP hosting (scan, load, GUI, state, parameter automation) — scan, instruments, effects in mixer slots, GUI (floating) and state done; parameter automation left
- [x] Automation clips
- [x] Audio recording (default input; input selection and latency compensation later)
- [x] FLAC export, stem export
- [x] Flatpak manifest

## v0.3 "Flow"

- [ ] Sidechain routing, send buses
- [ ] Pattern variations
- [ ] Command palette (`Ctrl/Cmd+K`), customizable shortcuts
- [ ] Light theme polish
- [ ] MIDI file import/export

## Later

- [ ] Time-stretching
- [ ] Plugin crash isolation (separate process)
- [ ] Touch-friendly layout
- [ ] Localization (EN + ES)
