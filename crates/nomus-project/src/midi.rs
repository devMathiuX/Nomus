//! Standard MIDI files: export a pattern, import notes.
//!
//! Export writes a type-1 file with a tempo track and one track per channel that has
//! notes or active steps (steps become 1-step notes on C4). Import reads type-0 and
//! type-1 files and returns the notes of every track and MIDI channel that has any,
//! converted to Nomus ticks.

use nomus_core::{Note, PatternId, Project, TICKS_PER_STEP};

/// Ticks per quarter note in exported files (a quarter note is four steps).
pub const PPQ: u16 = (TICKS_PER_STEP * 4) as u16;
/// Key used for step-sequencer steps in exported files.
pub const STEP_EXPORT_KEY: u8 = 60;
/// Longest pattern an import produces, in ticks (1024 steps).
const MAX_IMPORT_TICKS: u64 = 1024 * TICKS_PER_STEP as u64;

/// A MIDI file that could not be read.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MidiError {
    /// Not a standard MIDI file, or it ends early.
    #[error("not a valid MIDI file: {0}")]
    Invalid(&'static str),
    /// SMPTE time division, which Nomus does not read.
    #[error("MIDI files with SMPTE timing are not supported")]
    Smpte,
}

/// Notes of one track (and MIDI channel) of an imported file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTrack {
    /// Track name, or "Track N".
    pub name: String,
    /// Notes in Nomus ticks, sorted by `(start, key)`.
    pub notes: Vec<Note>,
}

/// What an imported MIDI file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiImport {
    /// First tempo in the file, in BPM.
    pub bpm: Option<f32>,
    /// Tracks with notes.
    pub tracks: Vec<ImportedTrack>,
}

impl MidiImport {
    /// Length that holds every note, in whole bars of 16 steps (at least one bar).
    pub fn length_steps(&self) -> u32 {
        let end = self
            .tracks
            .iter()
            .flat_map(|t| &t.notes)
            .map(|n| n.start + n.length)
            .max()
            .unwrap_or(0);
        let steps = end.div_ceil(TICKS_PER_STEP).max(1);
        steps.div_ceil(16) * 16
    }
}

fn vlq(out: &mut Vec<u8>, mut v: u32) {
    let mut bytes = [0u8; 4];
    let mut n = 0;
    loop {
        bytes[n] = (v & 0x7f) as u8;
        n += 1;
        v >>= 7;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(bytes[i] | if i > 0 { 0x80 } else { 0 });
    }
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&kind);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

fn meta_text(track: &mut Vec<u8>, kind: u8, text: &str) {
    let bytes = text.as_bytes();
    let len = bytes.len().min(0x0fff_ffff);
    track.extend_from_slice(&[0, 0xff, kind]);
    vlq(track, len as u32);
    track.extend_from_slice(&bytes[..len]);
}

/// Writes pattern `pattern` of `project` as a type-1 standard MIDI file. `None` if the
/// pattern does not exist.
pub fn export_pattern(project: &Project, pattern: PatternId) -> Option<Vec<u8>> {
    let pat = project.pattern(pattern)?;
    let mut tracks = Vec::new();

    let mut tempo = Vec::new();
    meta_text(&mut tempo, 0x03, &pat.name);
    let us_per_quarter = (60_000_000.0 / f64::from(project.bpm.max(1.0))).round() as u32;
    tempo.extend_from_slice(&[0, 0xff, 0x51, 3]);
    tempo.extend_from_slice(&us_per_quarter.to_be_bytes()[1..]);
    let ts = project.time_signature;
    let denominator_pow = ts.denominator.max(1).trailing_zeros() as u8;
    tempo.extend_from_slice(&[
        0,
        0xff,
        0x58,
        4,
        ts.numerator.max(1),
        denominator_pow,
        24,
        8,
    ]);
    tempo.extend_from_slice(&[0, 0xff, 0x2f, 0]);
    tracks.push(tempo);

    for (i, ch) in project.channels.iter().enumerate() {
        // (tick, is note-on, key, velocity)
        let mut events: Vec<(u32, bool, u8, u8)> = Vec::new();
        if let Some(row) = pat.rows.iter().find(|r| r.channel == ch.id) {
            for (step, s) in row.steps.iter().enumerate().filter(|(_, s)| s.on) {
                let start = step as u32 * TICKS_PER_STEP;
                events.push((start, true, STEP_EXPORT_KEY, s.velocity.clamp(1, 127)));
                events.push((start + TICKS_PER_STEP, false, STEP_EXPORT_KEY, 0));
            }
        }
        if let Some(row) = pat.notes.iter().find(|r| r.channel == ch.id) {
            for n in &row.notes {
                let key = n.key.min(127);
                events.push((n.start, true, key, n.velocity.clamp(1, 127)));
                events.push((n.start + n.length.max(1), false, key, 0));
            }
        }
        if events.is_empty() {
            continue;
        }
        // Note-offs first on equal ticks so repeated notes retrigger.
        events.sort_by_key(|&(t, on, key, _)| (t, on, key));
        let midi_channel = (i % 16) as u8;
        let mut track = Vec::new();
        meta_text(&mut track, 0x03, &ch.name);
        let mut last = 0;
        for (t, on, key, vel) in events {
            vlq(&mut track, t - last);
            last = t;
            let status = if on { 0x90 } else { 0x80 } | midi_channel;
            track.extend_from_slice(&[status, key, if on { vel } else { 64 }]);
        }
        track.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        tracks.push(track);
    }

    let mut out = Vec::new();
    let mut header = Vec::new();
    header.extend_from_slice(&1u16.to_be_bytes());
    header.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    header.extend_from_slice(&PPQ.to_be_bytes());
    chunk(&mut out, *b"MThd", &header);
    for t in &tracks {
        chunk(&mut out, *b"MTrk", t);
    }
    Some(out)
}

/// Reads bytes with bounds checks.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], MidiError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.data.len())
            .ok_or(MidiError::Invalid("unexpected end of data"))?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, MidiError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, MidiError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, MidiError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn vlq(&mut self) -> Result<u32, MidiError> {
        let mut v = 0u32;
        for _ in 0..4 {
            let b = self.u8()?;
            v = (v << 7) | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(MidiError::Invalid("bad variable-length number"))
    }

    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }
}

/// Notes per MIDI channel of one track.
type ChannelNotes = [Vec<Note>; 16];

/// Reads one track chunk: its name and its notes per MIDI channel. Sets `bpm` from the
/// first tempo event if not set yet.
fn read_track(
    body: &[u8],
    bpm: &mut Option<f32>,
    to_ticks: &dyn Fn(u64) -> u64,
) -> Result<(Option<String>, ChannelNotes), MidiError> {
    let mut t = Reader { data: body, pos: 0 };
    let mut name = None;
    let mut now = 0u64;
    let mut running = 0u8;
    // Per MIDI channel: notes, and held keys (start, velocity).
    let mut notes: [Vec<Note>; 16] = std::array::from_fn(|_| Vec::new());
    let mut held: Vec<(u8, u8, u64, u8)> = Vec::new();
    while !t.done() {
        now += u64::from(t.vlq()?);
        let mut status = t.u8()?;
        if status < 0x80 {
            if running == 0 {
                return Err(MidiError::Invalid("data byte without status"));
            }
            t.pos -= 1;
            status = running;
        }
        match status {
            0xff => {
                let meta = t.u8()?;
                let n = t.vlq()? as usize;
                let payload = t.take(n)?;
                match meta {
                    0x03 if name.is_none() => {
                        name = Some(String::from_utf8_lossy(payload).trim().to_owned());
                    }
                    0x51 if bpm.is_none() && n == 3 => {
                        let us = u32::from_be_bytes([0, payload[0], payload[1], payload[2]]);
                        if us > 0 {
                            *bpm = Some((60_000_000.0 / f64::from(us)) as f32);
                        }
                    }
                    0x2f => break,
                    _ => {}
                }
            }
            0xf0 | 0xf7 => {
                let n = t.vlq()? as usize;
                t.take(n)?;
            }
            0x80..=0xef => {
                running = status;
                let ch = status & 0x0f;
                let a = t.u8()? & 0x7f;
                let two = !matches!(status & 0xf0, 0xc0 | 0xd0);
                let b = if two { t.u8()? & 0x7f } else { 0 };
                let kind = status & 0xf0;
                let off = kind == 0x80 || (kind == 0x90 && b == 0);
                if kind == 0x90 && !off {
                    held.push((ch, a, now, b));
                } else if off && let Some(i) = held.iter().position(|h| h.0 == ch && h.1 == a) {
                    let (_, key, start, velocity) = held.remove(i);
                    let (s, e) = (to_ticks(start), to_ticks(now));
                    if s < MAX_IMPORT_TICKS {
                        notes[usize::from(ch)].push(Note {
                            start: s as u32,
                            length: (e.saturating_sub(s)).max(1) as u32,
                            key,
                            velocity: velocity.max(1),
                        });
                    }
                }
            }
            _ => return Err(MidiError::Invalid("unknown event")),
        }
    }
    Ok((name, notes))
}

/// Reads a standard MIDI file.
pub fn import(data: &[u8]) -> Result<MidiImport, MidiError> {
    let mut r = Reader { data, pos: 0 };
    if r.take(4)? != b"MThd" {
        return Err(MidiError::Invalid("missing MThd header"));
    }
    let header_len = r.u32()? as usize;
    let mut h = Reader {
        data: r.take(header_len)?,
        pos: 0,
    };
    let _format = h.u16()?;
    let ntracks = h.u16()?;
    let division = h.u16()?;
    if division & 0x8000 != 0 {
        return Err(MidiError::Smpte);
    }
    let ppq = u64::from(division.max(1));
    let to_ticks = |t: u64| t * u64::from(TICKS_PER_STEP) * 4 / ppq;

    let mut bpm = None;
    let mut tracks = Vec::new();
    for index in 0..ntracks {
        if r.done() {
            break;
        }
        let kind = r.take(4)?;
        let len = r.u32()? as usize;
        let body = r.take(len)?;
        if kind != b"MTrk" {
            continue; // unknown chunk
        }
        let (name, mut notes) = read_track(body, &mut bpm, &to_ticks)?;
        let used: Vec<usize> = (0..16).filter(|c| !notes[*c].is_empty()).collect();
        let base = name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Track {}", index + 1));
        for c in used {
            let mut list = std::mem::take(&mut notes[c]);
            list.sort_by_key(|n| (n.start, n.key));
            list.dedup_by_key(|n| (n.start, n.key));
            let name = if c == 9 {
                format!("{base} (drums)")
            } else {
                base.clone()
            };
            tracks.push(ImportedTrack { name, notes: list });
        }
    }
    Ok(MidiImport { bpm, tracks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomus_core::{Command, Note};

    #[test]
    fn exported_patterns_import_back() {
        let mut p = Project::with_default_kit();
        p.bpm = 128.0;
        let pat = p.patterns[0].id;
        let kick = p.channels[0].id;
        let notes = vec![
            Note {
                start: 0,
                length: 48,
                key: 64,
                velocity: 90,
            },
            Note {
                start: 30,
                length: 6,
                key: 67,
                velocity: 127,
            },
        ];
        Command::SetNotes {
            pattern: pat,
            channel: kick,
            notes: notes.clone(),
        }
        .apply(&mut p)
        .unwrap();
        Command::toggle_step(&p, pat, kick, 4)
            .unwrap()
            .apply(&mut p)
            .unwrap();
        let bytes = export_pattern(&p, pat).unwrap();
        assert_eq!(&bytes[..4], b"MThd");
        let back = import(&bytes).unwrap();
        assert!((back.bpm.unwrap() - 128.0).abs() < 0.01);
        let kick_track = back.tracks.iter().find(|t| t.name == "Kick").unwrap();
        // Steps come back as one-step notes on C4, next to the piano-roll notes.
        assert!(kick_track.notes.contains(&notes[0]));
        assert!(kick_track.notes.contains(&notes[1]));
        assert!(
            kick_track
                .notes
                .iter()
                .any(|n| n.key == STEP_EXPORT_KEY && n.length == TICKS_PER_STEP)
        );
        assert_eq!(back.length_steps(), 16);
    }

    #[test]
    fn reads_running_status_other_resolutions_and_zero_velocity_offs() {
        // Type 0, 480 PPQ, channel 10: two notes using running status, the second ended
        // by a note-on with velocity 0.
        let mut track = vec![0x00, 0x99, 36, 100]; // note on, key 36
        track.extend_from_slice(&[0x83, 0x60, 36, 0]); // +480 (running status) off
        track.extend_from_slice(&[0x00, 38, 80]); // on key 38
        track.extend_from_slice(&[0x81, 0x70, 0x89, 38, 0]); // +240, explicit off
        track.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);
        let mut file = Vec::new();
        chunk(&mut file, *b"MThd", &[0, 0, 0, 1, 0x01, 0xe0]);
        chunk(&mut file, *b"MTrk", &track);
        let m = import(&file).unwrap();
        assert_eq!(m.tracks.len(), 1);
        assert_eq!(m.tracks[0].name, "Track 1 (drums)");
        let q = TICKS_PER_STEP * 4;
        assert_eq!(
            m.tracks[0].notes,
            vec![
                Note {
                    start: 0,
                    length: q,
                    key: 36,
                    velocity: 100
                },
                Note {
                    start: q,
                    length: q / 2,
                    key: 38,
                    velocity: 80
                },
            ]
        );
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(import(b"").is_err());
        assert!(import(b"MThd\0\0\0\x06\0\0\0\x01\x80\0").is_err());
        let mut file = Vec::new();
        chunk(&mut file, *b"MThd", &[0, 0, 0, 1, 0, 96]);
        chunk(&mut file, *b"MTrk", &[0x00, 0x40, 0x40]);
        assert!(import(&file).is_err());
        file.truncate(file.len() - 2);
        assert!(import(&file).is_err());
    }
}
