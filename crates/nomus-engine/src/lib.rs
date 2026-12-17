//! The Nomus real-time audio engine.
//!
//! The engine runs on the audio thread and must never allocate, lock, perform I/O or
//! panic there. It consumes an immutable, compiled render plan derived from the
//! `nomus-core` model; it never reads the UI model directly. See `docs/architecture.md`.
//!
//! This crate is being built up in small steps; see `ROADMAP.md`.
#![deny(missing_docs)]
