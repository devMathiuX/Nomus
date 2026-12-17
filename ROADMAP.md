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
- [ ] Release workflow (msi/zip, dmg, AppImage/tar.gz)

## v0.1 "First Beat"

- [x] Channel Rack / step sequencer (grid, per-step velocity, swing, mute/solo, volume/pan); extendable step count UI pending
- [x] Built-in instruments: sampler (one-shot), 2-osc subtractive synth, drum synth
- [ ] Patterns: create, clone, rename, colour — create/clone/rename/colour in model; UI create done
- [ ] Piano Roll: draw, select, move, resize, delete, snap, velocity lane, quantize
- [ ] Playlist: patterns and audio clips on tracks, loop region, zoom/scroll
- [ ] Mixer: inserts with volume, pan, mute/solo, peak meters, 4 FX slots, master
- [ ] Built-in effects: 3-band EQ, compressor, delay, reverb, master limiter
- [ ] Transport: play/stop/record-arm, BPM, time signature, metronome — all but record-arm done (record-arm lands with audio recording)
- [x] Browser: sample files with preview
- [x] Project: new/open/save/save-as, autosave, crash recovery
- [ ] Export: WAV 16/24/32-bit float stereo mixdown — pattern export done; song export lands with the Playlist
- [ ] MIDI keyboard input to the selected channel

## v0.2 "Open Door"

- [ ] CLAP hosting (scan, load, GUI, state, parameter automation)
- [ ] Automation clips
- [ ] Audio recording
- [ ] FLAC export, stem export
- [ ] Flatpak manifest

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
