<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-lockup.svg">
    <img src="assets/brand/logo-lockup-on-light.svg" alt="nomus" height="72">
  </picture>
</p>

<p align="center"><em>Order from noise.</em></p>

Nomus is a fast, focused, cross-platform beat-making and production environment for
**Windows, macOS and Linux**, written in Rust. It keeps the workflow producers love
(step sequencer, patterns, piano roll, playlist, mixer) while being radically lighter:
it aims to open in under a second, idle near 0 % CPU and ship as a single small binary.

> **Status:** early development. The Channel Rack plays a beat through the built-in drum
> synth with sample-accurate timing; most v0.1 features are still to come.
> See [ROADMAP.md](ROADMAP.md).

![Nomus main window: Channel Rack with a kick, snare and hat pattern](docs/images/screenshot.png)

The name comes from Greek *nómos*: "law, order", and also "melody, musical mode".

## Features (v0.1 "First Beat", in progress)

- Channel Rack / step sequencer with per-step velocity, swing, mute/solo, volume/pan
- Built-in sampler, 2-oscillator synth and drum synth
- Patterns, piano roll, playlist, mixer with effects
- Unlimited undo/redo for every edit
- Human-readable, versioned project files (RON)

## Install

Download the latest version for your system from
**[devmathiux.github.io/Nomus](https://devmathiux.github.io/Nomus/)**, or pick a package
(Windows installer or `.zip`, macOS `.dmg`, Linux `.AppImage`, `.deb` or `.tar.gz`) from
[GitHub releases](https://github.com/devMathiuX/Nomus/releases). Nomus checks for new
versions once a day and can install them itself (About > Check for updates).

## Build from source

Requires the Rust toolchain pinned in `rust-toolchain.toml` (installed automatically by
`rustup`).

```sh
# Linux only: system libraries
sudo apt install libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev

cargo run --release
```

Regenerate brand assets (SVG logos, app icons) with `cargo xtask brand`.

## Keyboard

| Action | Shortcut |
|---|---|
| Play / stop | `Space` |
| Undo / redo | `Ctrl/Cmd+Z`, `Ctrl/Cmd+Shift+Z` (or `Ctrl+Y`) |
| New / open / save / save as | `Ctrl/Cmd+N` / `+O` / `+S` / `+Shift+S` |
| Metronome | `M` |
| Record arm (MIDI in pattern mode, audio in song mode) | `R` |
| Step velocity | right-drag a lit step |
| Export audio (WAV, FLAC) | `Ctrl/Cmd+R` |
| Toggle browser | `Ctrl/Cmd+B` |
| Preview / add sample | click / double-click a file in the browser |
| Pattern / song mode | `L` |
| Playlist: place / delete clip, loop region | click / right-click, drag the ruler |
| Piano Roll: draw / delete | click / right-click (or select and `Delete`) |
| Piano Roll: select all / quantize | `Ctrl/Cmd+A` / `Q` |
| Playlist / Channel Rack / Piano Roll / Mixer | `F5` / `F6` / `F7` / `F9` |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/architecture.md](docs/architecture.md).

## License

Nomus is free software under the [GNU GPL v3.0 or later](LICENSE). Bundled fonts
(Space Grotesk, JetBrains Mono) are under the SIL Open Font License 1.1; see
`assets/brand/fonts/`.
