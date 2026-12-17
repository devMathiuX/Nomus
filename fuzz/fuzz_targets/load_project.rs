//! The project loader must never panic, whatever bytes it is given.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = nomus_project::from_str(text);
    }
});
