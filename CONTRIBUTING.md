# Contributing to Nomus

## Workflow

1. Branch from an up-to-date `main` (`feat/…`, `fix/…`, `perf/…`, `refactor/…`, `docs/…`, `ci/…`).
2. Keep pull requests small and focused: one logical change, ideally under 400 changed
   lines (excluding generated assets and lockfiles).
3. Use [Conventional Commits](https://www.conventionalcommits.org/), e.g.
   `feat(engine): add sample-accurate note scheduling`.
4. The PR description covers: what changed, why, how it was tested, performance impact,
   and every new dependency with its license and size.
5. PRs are squash-merged once CI is green on Linux, Windows and macOS. Checks are never
   bypassed, skipped or disabled, and failing tests are never ignored to get a merge.
6. Significant decisions (architecture, dependencies, file formats, public behaviour)
   get an ADR in `docs/adr/NNNN-title.md`.
7. Update `ROADMAP.md` and `CHANGELOG.md` in the PR that completes an item.

**Definition of done:** CI green on all three OSes; tests added or updated; no new clippy
warnings; no allocations or locks on the audio thread; performance budgets respected;
docs updated if behaviour changed.

## Real-time rules (audio thread)

On the audio thread you must **never**:

- allocate or free heap memory,
- take a lock (`Mutex`, `RwLock`, blocking channels),
- do I/O (files, network, stdout, logging),
- call into the GUI,
- panic (use `debug_assert!` and saturating/checked arithmetic).

Instead:

- UI → audio communication goes through `rtrb` command queues; audio → UI (meters,
  playhead, plugin events) through separate queues.
- Graph changes are compiled off-thread into a new render plan and swapped in; the old
  plan is sent back to be freed off the audio thread.
- All buffers are preallocated for the maximum block size at stream start.
- The process loop is tested under an allocation guard (`assert_no_alloc`).
- Flush-to-zero / denormals-are-zero is enabled on the audio thread.
- Note and automation events carry a frame offset inside the block (sample-accurate).

## Code style

- `cargo fmt` and `cargo clippy --workspace --all-targets -- -D warnings` must pass
  (pedantic lints are on workspace-wide, with a few documented exceptions in `Cargo.toml`).
- `thiserror` in libraries, `anyhow` only in the binary.
- Rustdoc on public items; `nomus-core` and `nomus-engine` deny missing docs.
- Every new dependency must be GPL-3.0-compatible; `cargo deny check` enforces this.
