# 11. Delay compensation

- Status: accepted
- Date: 2026-12-25

## Context

Some plugins need a moment of sound before they can answer (pitch correction, linear-phase
filters), and report it as latency. Audio devices add their own delay on the way out and on
the way in. Without compensation, a processed track plays late and a recorded voice lands
late in the song.

## Decision

- **Plugins.** Before each block the engine works out, from the plan and the plugins that
  are running, how late each mixer insert receives and leaves its sound (`delay::Alignment`).
  Channels, sends, sidechain keys, the dry part of the effect mix and the metronome are
  delayed to match the slowest path. The buffers are allocated when the engine starts and
  hold up to 65 536 frames; more latency than that is not compensated.
- **Exports** render the extra frames and leave the same number out at the start.
- **Recording.** The output callback notes when the transport start is heard, and the input
  callback when the first frame was captured, both from the timestamps of the driver. The
  writer leaves out (or fills in with silence) the difference, so the take needs no offset in
  the project.
- **Transport.** Playing starts once the input delivers sound, so its waking up is not lost.

## Consequences

- With latent plugins, playing starts later by their latency, as in other DAWs.
- The result depends on the timestamps the driver gives; a device that reports them wrong
  leaves its error in the take. There is no manual offset yet.
- Live input is not monitored through the engine, so this does not affect it.
