# Fuzzing

```sh
cargo install cargo-fuzz
cargo +nightly fuzz run load_project
```

The `load_project` target feeds arbitrary text to `nomus_project::from_str`, which must
return an error and never panic on malformed input.
