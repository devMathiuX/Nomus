# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.5.0] - 2026-12-25

### Added

- New Mixer, laid out like FL Studio's: click a strip to select it and its effect chain
  shows on the right, with ten slots (there were four). Click an empty slot to search
  Nomus effects and scanned plugins in one list; the plugin's editor opens at once.
- Switch an effect off without removing it, set how much of it is heard, drag effects to
  reorder the chain (plugins keep running and their automation follows), or switch a
  track's whole chain off.
- Playlist tracks can feed a mixer insert, so recordings and other audio clips go through
  its effects. Set it in the insert's "Inputs" or by right-clicking a track header.
- Colours and names for mixer inserts and Playlist tracks. Audio clips take their track's
  colour, or that of the insert it feeds, and channels show their insert's colour.
- Plugins in the browser have a "+" button: instruments go to the Channel Rack, effects
  to the selected mixer track. Effects can also be dragged onto a strip or slot.
- Closing Nomus with unsaved changes asks whether to save them, however it is closed. A
  take being recorded and changes made inside a plugin's own window count too.
- If Nomus crashes while recording, the take is kept (up to its last second) and offered
  back at the next start.

### Changed

- Nomus remembers the plugins it found, so there is no need to scan in every session.
- VST3 plugins that do not call themselves effects (such as key analyzers) are offered as
  effects too.
- Project files are now format 6. Older projects open as before; older versions of Nomus
  cannot open projects saved by this one.
- Windows: the top bar is now the title bar. Minimize, maximize and close sit at its
  right end, its empty parts move the window (double-click maximizes), and the project's
  name shows in the middle.
- The Slice tool cuts on the finest grid lines in view instead of the snap (which
  starts at one bar): steps at the normal zoom, half and quarter steps when zoomed in.
  The lines show on the clip under the pointer. Hold Alt to cut audio anywhere, and
  drag down to cut several tracks at once.
- With the snap off (or Alt held), audio clips move and resize freely instead of by
  one step.
- Small clips can be moved: their edges no longer cover the whole clip.
- The pieces of a cut-up audio clip share one engine channel, so a song can hold any
  number of them.
- Changing the tempo no longer cuts the end of recordings and other audio clips: they keep
  their length in seconds. A beat cut up and rearranged stays on the grid.
- The question about unsaved changes when starting or opening another project is now drawn
  by Nomus, in the interface language.

### Fixed

- Opening another project with the same plugin in the same place now loads that project's
  plugin settings.
- Windows: the Nomus logo shows on `nomus.exe`, the taskbar, the shortcuts and `.nomus`
  files.
- Cutting an audio clip no longer makes a tiny bump where the two pieces meet.
- Cutting an automation clip keeps its curve in both pieces.
- Exporting a song without a loop region always writes the whole song. It used to start at
  the song position marker.
- Work recovered after a crash is also offered when Nomus is started by opening a project
  file, and stays available until it is restored or discarded.
- Recorded takes land where you sang them: the delay of the audio device is measured and
  taken out, with or without the count-in, and the song waits until the input is awake.
- Plugins that need time to work (such as pitch correction) no longer make their track
  late: everything else waits for them, in playback and in exports.
- A microphone on input 1 of a two-input interface is heard on both sides, not only on the
  left.
- Editing the Playlist while the song plays no longer cuts the audio clips that are
  sounding.
- If the audio device is unplugged or the default output changes, Nomus goes on through
  the new one. A take that loses its input keeps what was recorded.
- Plugins receive the project's tempo, time signature and song position; they always got
  120 BPM.
- Undoing the removal of a plugin brings back its last settings, and plugins that ask to
  be restarted are.
- Bars of 6/8, 7/8 and 12/8 have their right length (they lasted twice as long), and the
  metronome counts eighths in them.
- Dragging one of several selected clips moves them all.
- Audio files and takes of up to 30 minutes load whole (the limit was 10), and a damaged
  or cut-off file plays what can be read.
- Projects with large plugin settings can always be opened again after saving, up to
  512 MiB (saving over the limit now warns and keeps the previous file).
- Files that were missing are looked for again when a project opens.
- Messages, menus, the export window, shortcuts and updates are shown in Spanish when
  that is the chosen language.

## [0.4.0] - 2026-12-19

### Added

- VST3 plugins: "Scan for plugins" now also finds `.vst3` bundles in the standard
  folders (Windows `C:\Program Files\Common Files\VST3`, macOS
  `/Library/Audio/Plug-Ins/VST3`, Linux `~/.vst3` and `/usr/lib/vst3`, plus
  `VST3_PATH`). VST3 instruments go in the Channel Rack and effects in mixer slots,
  with their own editor window, parameter automation, and state saved in the project.
  A plugin installed as both CLAP and VST3 shows " (VST3)" after its name.
- Playlist tools like FL Studio: Draw (P), Select (E), Slice (C), Mute (T) and
  Delete (D), plus a snap menu (bar, beat, step, none).
- Clip editing: slice a clip in two, trim it from either edge, fade in and fade out
  (drag the corner handles), clip gain in dB, mute a single clip, duplicate (Ctrl+D)
  and delete. A clip inspector shows the selected clip's gain, fades and mute.
- Track headers with mute, solo and record-arm per Playlist track.
- Follow playhead in the Playlist and Piano Roll: the view turns the page as the song
  plays.
- Velocity graph under the Channel Rack: drag each step's level.
- Spanish language (Settings > Language). It starts in Spanish when the system is.

### Changed

- New look: darker blue-grey panels, one violet accent, green only for play and the
  playhead, red only for recording. The top bar is grouped (file, transport and
  count-in, pattern/song, tempo, clock, level) and the clock uses tabular digits.
- Pattern selector, variations and swing moved from the top bar to the Channel Rack.
- Recording controls are a small status pill in the Playlist; the input choice lives in
  the Mixer.
- Settings open in the centre of the window. The engine load readout is gone.
- The bottom panel keeps its size when the Mixer is open, and Nomus remembers the last
  view, bottom panel and its height.
- Mouse help moved behind the "?" button instead of a line of text.

## [0.3.1] - 2026-12-18

### Added

- Recording bar in the Playlist: one Record button records the microphone from the
  start marker onto the chosen track, with a one-bar count-in, metronome and input
  choices. The take is drawn live (red, with its level) and becomes an audio clip.
- Drag files from the browser onto a Playlist track (a ghost shows the real length) or
  onto the Channel Rack.
- Audio clips show their waveform, so a clip's length matches its sound.
- Settings window (top right): theme, reduce motion, sample folders, keyboard shortcuts.
- Song position marker that moves freely: drag along the Playlist ruler (no snapping)
  and playback starts exactly there, even inside an audio clip. Ctrl+drag the ruler
  selects a loop region, like FL Studio.
- Time in seconds everywhere: the top bar shows minutes:seconds (with bar:beat:step),
  the ruler shows the time under each bar, and the marker shows its exact time.
- Browser folder menu: Music, Downloads, Desktop, Documents, Home, Recordings, or any
  folder you choose; the browser remembers it. Also in Settings.
- Selected-file panel in the browser: length, sample rate, waveform and preview
  position.
- Bottom panel: show the Channel Rack, Piano Roll or Mixer under the main view, so
  both can be used at once (resizable; toggle next to the view tabs).
- Icons instead of text buttons for record, stop, count-in, metronome, settings and
  browser folders.
- FL Studio mouse controls in the Playlist and Piano Roll: Ctrl + mouse wheel zooms at
  the cursor, Page Up / Page Down zoom, the middle button drags the view, right-drag
  deletes every clip or note it passes over (one undo step), and Alt ignores the snap.
  Playlist keys: Home (back to the start), Shift+0 (centre on the song position),
  Shift+4 (show the whole song). Hover the hint next to the zoom for the full list.

### Fixed

- Stopping during the count-in no longer leaves a clip pointing at an empty file.
- Windows: no console window opens next to Nomus.
- Stopping playback (Space) silences audio clips and the browser preview instead of
  letting a song play to its end.
- The browser preview can be stopped: click the file again, the Stop button, or Esc.
  It also stops when playback starts or the folder changes.
- Audio clips stop at their right edge; clip names stay inside their clip.
- The transport starts once the input is open, so recorded takes line up with the song.

## [0.3.0] - 2026-12-18 "Flow"

### Added

- Command palette (`Ctrl/Cmd+K`): type part of a command's name (transport, views,
  file, export, plugins, theme, updates) and press Enter. Shows each command's shortcut.
- MIDI files: File > Export pattern as MIDI (type 1, one track per channel; steps
  become C4 notes) and File > Import MIDI (each track with notes becomes a synth
  channel in a new pattern).
- Pattern variations: `+V` next to the pattern menu (or "New pattern variation" in
  the palette) copies the current pattern into its variation family (`Verse · B`,
  `· C`, ...). Lettered chips switch between variations, and Alt+click on a pattern
  clip in the Playlist cycles it through its family.
- Send buses: each insert can send post-fader to up to four higher-numbered inserts
  (`+ Send` on the strip; one knob per send, right-click to remove). Soloing an insert
  keeps the buses it feeds audible, and stems include their sends.
- Sidechain: the built-in compressor can be keyed by a lower-numbered insert (SIDECHAIN
  in its editor). The key is taken after that insert's effects and before its fader,
  so a muted kick can still duck a bass.
- Customizable keyboard shortcuts: "Keyboard shortcuts…" (browser panel or palette)
  lists every palette command; click one and press the new keys (Esc cancels,
  Backspace removes it). A key taken from another command moves. Saved per user in
  `keymap.txt` next to the autosave; menus, tooltips and the palette show the current
  keys.
- The theme (Nomus Night or Nomus Paper) and "Reduce motion" are remembered between
  runs. On first start the theme follows the system's light or dark mode.

## [0.2.0] - 2026-12-18 "Open Door"

### Added

- Plugin parameter automation: pick a parameter in a plugin's window (channel or mixer
  slot) and press Automate to add an automation clip for it. The engine sends the
  values to the plugin as CLAP parameter events at each block, only when they change.
- CLAP effect plugins in mixer slots: right-click a slot > Plugins. They process the
  track in blocks on the audio thread (no allocation), keep their state in the project,
  open their editor from the slot, and are included in exports and stems. Mixing now
  runs per block and per track.
- Installers: a per-user Windows installer (Start menu entry, optional desktop icon,
  `.nomus` file association, uninstaller, no administrator rights) and a Linux `.deb`.
  The in-app updater updates `.deb` installs through `pkexec dpkg -i` and leaves Flatpak
  installs to Flatpak. Opening a `.nomus` file from the system opens it in Nomus.
- FLAC export (16-bit dithered or 24-bit) from the export dialog, renamed "Export audio".
- Stem export: one file per mixer track that has channels routed to it, into a chosen
  folder.
- Audio recording: with record armed in song mode, the default audio input is recorded
  while the transport runs (32-bit float WAV next to the project) and placed as an audio
  clip where playback started, on the first free track. One undo step.
- `nomus-plugins`: CLAP bundle discovery (standard paths and `CLAP_PATH`) and plugin
  listing through clack-host (groundwork for CLAP hosting).
- CLAP instrument plugins: scan from the browser's Plugins tab (on request, never at
  start-up) and double-click to add a plugin channel. Steps, piano-roll notes, auditions
  and live MIDI play it sample-accurately; processing stays allocation-free. Plugin
  editors, saved plugin state, effect plugins and export with plugins are still to come.
- In-app updates: once a day Nomus checks GitHub for a newer release and offers it in a
  pop-up (update now, later, skip this version). The package for the current install
  (Windows zip, Linux AppImage or tar.gz, macOS dmg) is downloaded, verified against the
  release's SHA-256 list and put in place; "Restart now" opens the new version. Also
  under About > Check for updates. `NOMUS_NO_UPDATE_CHECK=1` turns the daily check off.
- Download page at https://devmathiux.github.io/Nomus/ (GitHub Pages, `site/`): offers
  the latest release's package for the visitor's system, in English and Spanish.

- Automation clips: right-click a channel name, Automate, Volume or Pan to add a clip
  to the Playlist. Double-click it to edit the curve (click adds a point, drag moves,
  right-click deletes; one undo step per gesture). Song playback and exports follow the
  curve, holding the last value after a clip; loops starting mid-curve start from the
  value the song has there.

- Drop audio files (wav, mp3, flac, ogg, aiff) from the file manager onto the Playlist:
  each becomes a clip as long as the file, at the drop position (next free tracks for
  several files). Dropped on the Channel Rack they become sampler channels; anywhere
  else they go to the song end.

- Recording input picker at the top of the Mixer: choose the microphone or line input
  (or the system default). The choice is remembered; devices are listed when the Mixer
  first opens and with Refresh.

### Changed

- Channel name buttons in the rack have a fixed width; long names end with an ellipsis.

## [0.1.0] - 2026-12-17 "First Beat"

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
- File menu and shortcuts: New, Open, Save, Save as (`.nomus` files, atomic writes),
  unsaved-changes prompt and a dirty marker in the window title.
- Autosave every 30 s while there are unsaved edits, and crash recovery on next launch.
- `cargo-fuzz` target for the project loader (`fuzz/`).
- Per-step velocity: right-drag a lit step; the fill height shows velocity.
- Sample decoding (WAV, AIFF, FLAC, Ogg Vorbis, MP3) with resampling to the engine rate,
  a one-shot sampler voice with click-free retrigger, and an engine preview voice.
- Sample browser: navigate folders, click a file to preview it, double-click (or
  right-click) to add it to the Channel Rack as a sampler channel.
- Piano Roll: draw (click), move and resize (drag), box-select, delete (right-click or
  `Delete`), snap (off, 1/4 step, 1/2 step, step, beat), quantize (`Q`), a velocity lane
  and key audition. Notes play sample-accurately at 96 PPQ, loop with the pattern, and
  are stored in the project (format version 3; older files load unchanged).
- Release workflow: tagged builds publish a Windows zip, a universal macOS dmg and a
  Linux AppImage and tar.gz with SHA-256 checksums.
- Record arm (`R`): while playing in pattern mode, MIDI keyboard notes are recorded into
  the current pattern on the selected channel, looping as overdub; each take is one undo
  step.
- Single-key shortcuts (`M`, `L`, `R`) no longer fire while typing in a text field.
- Pattern Edit menu: rename, colour, clone and delete the current pattern.
- Step count control above the Channel Rack (drag or type, 1 to 256 steps).
- Playlist: place pattern clips on 16 tracks (click), move between tracks and resize
  (drag), delete (right-click), audio clips from the browser, a loop region (drag the
  ruler, right-click to clear), zoom and bar/beat snap. `PAT`/`SONG` switch (`L`) picks
  what the transport plays; the song compiles to one flat render plan (format version 4).
- Mixer: master plus 16 inserts with volume, pan, mute/solo, post-fader peak meters and
  four effect slots each; channels route to an insert from their context menu. Built-in
  effects: 3-band EQ, compressor, tempo-synced delay, reverb; the master always ends in
  a peak limiter with an adjustable ceiling (format version 5).
- MIDI keyboard input (midir): every input port is opened at start-up and plays the
  selected channel (outlined in the Channel Rack; click a channel name to select it).
  Notes travel from the MIDI driver straight to the audio thread through a lock-free
  queue.
- WAV export (`Ctrl/Cmd+R`): 16-bit (TPDF-dithered), 24-bit or 32-bit float stereo
  mixdown of the song (or current pattern) with a release tail, rendered by the live engine code.
- Swing knob, time-signature selector and metronome (`M`) with bar accent.
- Tempo drags are one undo step per gesture.
- Two-oscillator subtractive synth: 8 voices, PolyBLEP saw/square, triangle, sine,
  resonant TPT state-variable low-pass, ADSR; instrument editor window with knobs.
- "+ Add channel" menu (kick, snare, hat, synth) and "Delete channel" context menu.
- Project format version 2 (synth parameters), with automatic migration of v1 files.

[Unreleased]: https://github.com/devMathiuX/Nomus/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/devMathiuX/Nomus/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/devMathiuX/Nomus/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/devMathiuX/Nomus/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/devMathiuX/Nomus/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/devMathiuX/Nomus/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/devMathiuX/Nomus/releases/tag/v0.1.0
