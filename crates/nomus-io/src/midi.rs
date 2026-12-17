//! MIDI keyboard input (midir).
//!
//! Every input port present at start-up is opened. Messages are parsed on the driver's
//! thread and pushed into the engine's lock-free MIDI queue, so they reach the audio
//! thread within one block without touching the UI.

use std::sync::{Arc, Mutex};

use midir::{Ignore, MidiInput, MidiInputConnection};
use nomus_engine::MidiEvent;
use rtrb::Producer;

/// Parses one raw MIDI message (any channel). Returns `None` for messages Nomus ignores.
pub fn parse_midi(bytes: &[u8]) -> Option<MidiEvent> {
    let (&status, data) = bytes.split_first()?;
    match (status & 0xF0, data) {
        (0x90, &[key, velocity, ..]) if velocity > 0 => Some(MidiEvent::NoteOn {
            key: key & 0x7F,
            velocity: velocity & 0x7F,
        }),
        (0x80 | 0x90, &[key, _, ..]) => Some(MidiEvent::NoteOff { key: key & 0x7F }),
        // CC 120 (all sound off) and 123 (all notes off).
        (0xB0, &[120 | 123, ..]) => Some(MidiEvent::AllNotesOff),
        _ => None,
    }
}

/// Open MIDI input connections; dropping this closes them.
pub struct MidiInputs {
    _connections: Vec<MidiInputConnection<()>>,
    names: Vec<String>,
}

impl std::fmt::Debug for MidiInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MidiInputs")
            .field("ports", &self.names)
            .finish_non_exhaustive()
    }
}

impl MidiInputs {
    /// Opens every available input port and forwards its notes to `queue`. Ports that
    /// fail to open are skipped (and logged); having no MIDI at all is not an error.
    pub fn connect_all(queue: Producer<MidiEvent>) -> Self {
        let queue = Arc::new(Mutex::new(queue));
        let mut connections = Vec::new();
        let mut names = Vec::new();
        let ports = match MidiInput::new("Nomus") {
            Ok(m) => m.ports(),
            Err(e) => {
                tracing::warn!("MIDI unavailable: {e}");
                return Self {
                    _connections: connections,
                    names,
                };
            }
        };
        for port in ports {
            let Ok(mut input) = MidiInput::new("Nomus") else {
                continue;
            };
            input.ignore(Ignore::All);
            let name = input
                .port_name(&port)
                .unwrap_or_else(|_| "MIDI input".into());
            let q = Arc::clone(&queue);
            match input.connect(
                &port,
                "nomus-in",
                move |_stamp, bytes, ()| {
                    if let Some(e) = parse_midi(bytes)
                        && let Ok(mut q) = q.lock()
                    {
                        // A full queue drops the event rather than blocking the driver.
                        let _ = q.push(e);
                    }
                },
                (),
            ) {
                Ok(c) => {
                    tracing::info!(port = %name, "MIDI input connected");
                    connections.push(c);
                    names.push(name);
                }
                Err(e) => tracing::warn!(port = %name, "MIDI input failed: {e}"),
            }
        }
        Self {
            _connections: connections,
            names,
        }
    }

    /// Names of the connected ports.
    pub fn port_names(&self) -> &[String] {
        &self.names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notes_on_any_channel() {
        assert_eq!(
            parse_midi(&[0x93, 60, 100]),
            Some(MidiEvent::NoteOn {
                key: 60,
                velocity: 100
            })
        );
        assert_eq!(
            parse_midi(&[0x80, 60, 64]),
            Some(MidiEvent::NoteOff { key: 60 })
        );
        assert_eq!(
            parse_midi(&[0x90, 60, 0]),
            Some(MidiEvent::NoteOff { key: 60 }),
            "note-on with velocity 0 is a note-off"
        );
        assert_eq!(parse_midi(&[0xB0, 123, 0]), Some(MidiEvent::AllNotesOff));
        assert_eq!(parse_midi(&[0xB0, 7, 100]), None, "other CCs ignored");
        assert_eq!(parse_midi(&[0xF8]), None, "clock ignored");
        assert_eq!(parse_midi(&[]), None);
        assert_eq!(parse_midi(&[0x90, 60]), None, "truncated note-on");
    }
}
