# 3. Edits are invertible commands

- Status: accepted
- Date: 2026-12-17

## Context

Nomus needs unlimited undo/redo and edits that are replayable in tests.

## Decision

Every mutation of the project is a `nomus_core::Command`. `Command::apply` validates the
command, mutates the project, and returns the **exact inverse** command (rather than
having separate `do`/`undo` methods). `History` stores inverses on the undo stack; undoing
applies the inverse and stores *its* inverse on the redo stack.

Supporting rules that keep inverses exact:

- Step rows in a pattern are kept sorted by channel id (canonical order), so removing and
  re-adding a row restores the same structure.
- Commands that create an id also restore the id counter on undo.
- Values are clamped on apply; the inverse carries the *previous* stored value.
- Continuous gestures (knob drags) preview by applying commands without recording, then
  record a single command for the whole gesture.

A property test applies random command sequences and checks that `apply(inverse)`
restores the previous state bit-for-bit, and that undoing all history returns to the start.

## Consequences

Adding a mutation means adding a command variant and its inverse, covered by the
property test generator.
