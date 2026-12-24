# 10. Mixer routing and effect instances

- Status: accepted
- Date: 2026-12-17

## Context

v0.1 needs a mixer (inserts, master, four effect slots each) and built-in effects with
state that must survive plan swaps (delay lines, reverb tails) and buffers that must
never be allocated or freed on the audio thread.

## Decision

- **Model.** `Project::mixer` holds 16 inserts and the master (`MixerTrack`: volume,
  pan, mute, solo, `[Option<Effect>; 4]`) plus the master limiter ceiling;
  `Channel::insert` routes a channel (`0` = master). Edits are whole-track
  `SetMixerTrack` commands, so knob gestures preview and commit like everywhere else.
- **Plan vs. state.** The render plan carries only parameters (`PlanMixer`); delay time is
  converted from beats to seconds at compile time. Effect *instances* (`EffectUnit`,
  with their buffers) live in the engine, one per slot.
- **Instance lifecycle.** `FxSync` on the UI thread remembers which effect kind each slot
  has on the engine. When a compiled plan needs a different kind, it builds the unit (and
  allocates its buffers) on the UI thread and sends `EngineCommand::SetEffect` *before*
  the plan; the replaced unit goes back through the garbage queue (now a `Garbage`
  enum of plans and effects). Parameter changes reach existing units through the plan
  and `EffectUnit::set_params`, which never allocates. A slot only processes when its
  unit's kind matches the plan, so a swap in flight never misroutes audio.
- **Signal flow per sample.** Voices sum into their track's accumulator; each insert
  runs its chain, applies its gain and pan, and adds into the master; the master runs
  its chain and gain, then click and preview are added, then the always-on limiter
  (instant attack, 80 ms release, hard clamp at the ceiling). Inserts with no input and
  no effects are skipped. Post-fader peaks for every track are sent once per block.
- **Effects** are plain DSP in `nomus-dsp`: RBJ biquads (low shelf, peak, high shelf),
  a stereo-linked feed-forward compressor, a 2 s stereo feedback delay and a
  Freeverb-style reverb (8 combs, 4 allpasses per side, tunings scaled to the rate).

## Consequences

- Sends, sidechains and per-insert routing to other inserts are v0.3 work.
- Inserts are processed per sample; block processing is an optimization for later if
  benchmarks require it.

## Update (2026-12-24): longer chains, bypass and reordering

- Tracks have ten slots. Project format 6 reads shorter chains from older files and pads
  them with empty slots.
- `MixerTrack::slots` holds what applies to any effect: off switch, mix and a `uid` that
  identifies a plugin within its track. The plan reduces switch and mix to one wet level
  per slot (`PlanTrack::wet`). The engine glides to it over 10 ms, so switching never
  clicks, and skips a slot at zero while keeping its instance.
- Reordering is its own command, `MoveEffect`, because automation clips point at slots
  and must follow in the same undo step. After any edit (undo included) the UI matches
  running plugins to slots by `uid` and sends `SwapFxPlugins`, so a moved plugin is never
  restarted.
- Audio clips feed the insert of their Playlist track (`PlaylistTrack::insert`).
