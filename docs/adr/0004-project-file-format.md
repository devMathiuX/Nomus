# 4. Project file format

- Status: accepted
- Date: 2026-12-17

## Context

Projects must stay readable across Nomus versions and must never crash the app when a
file is malformed or malicious.

## Decision

- Files are RON: `(format_version: N, project: (...))`.
- Loading first reads only `format_version`, then runs `migrate` step by step up to the
  current version, then deserializes and **validates** (clamps numbers, drops rows for
  unknown channels, rejects duplicate ids, repairs the id counter).
- Files above 64 MiB and nesting deeper than 64 levels are rejected.
- Files from a newer Nomus are rejected with a clear error rather than partially loaded.
- An `insta` snapshot of the serialized demo project makes every format change intentional;
  a property test asserts the loader never panics on arbitrary input, and the
  `fuzz/` crate has a `cargo-fuzz` target (`load_project`).

## Consequences

Any change to serialized types bumps `FORMAT_VERSION` and adds a migration step.
