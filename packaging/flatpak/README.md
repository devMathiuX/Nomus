# Flatpak

`io.github.devmathiux.Nomus.yml` builds Nomus against the freedesktop 26.08 runtime
with the stable Rust SDK extension. The build is offline, so the crates from
`Cargo.lock` are listed in `cargo-sources.json`, generated with
[flatpak-cargo-generator](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo):

```sh
pip install aiohttp tomlkit
curl -LO https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
flatpak-builder --user --install --force-clean build-flatpak \
  packaging/flatpak/io.github.devmathiux.Nomus.yml
flatpak run io.github.devmathiux.Nomus
```

`cargo-sources.json` is generated, not committed: the Flatpak workflow
(`.github/workflows/flatpak.yml`) regenerates it on every run and uploads a
`.flatpak` bundle (attached to the GitHub release for `v*` tags).

## Sandbox

| Permission | Why |
| --- | --- |
| `wayland`, `fallback-x11`, `dri` | Window and GPU rendering |
| `pulseaudio` | Audio in/out (ALSA through PulseAudio/PipeWire) |
| `device=all` | ALSA sequencer for MIDI keyboards |
| `xdg-music`, `xdg-documents` | Default project, sample and export folders (others via portals) |
| `~/.clap:ro` | User-installed CLAP plugins |

CLAP plugins packaged as `org.freedesktop.LinuxAudio.Plugins.*` extensions are found
through `CLAP_PATH=/app/extensions/Plugins/clap`. Plugins installed system-wide in
`/usr/lib/clap` are not visible inside the sandbox.
