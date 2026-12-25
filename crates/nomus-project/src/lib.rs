//! The Nomus project file format.
//!
//! Projects are stored as [RON](https://github.com/ron-rs/ron) with an explicit
//! `format_version`. Loading upgrades older versions through [`migrate`] step by step,
//! so every historical file keeps opening. Loading never panics on malformed input.

use std::io::Write as _;
use std::path::{Path, PathBuf};

pub mod midi;

use nomus_core::Project;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// File extension of Nomus projects (`.nomus`).
pub const EXTENSION: &str = "nomus";

/// The format version written by this build.
///
/// History:
/// * 1: initial format.
/// * 2: `Instrument::Synth` carries `SynthParams` (`Synth` becomes `Synth((...))`).
/// * 3: patterns carry piano-roll `notes` (absent in older files, which read as empty).
/// * 4: the project carries a `playlist` (absent in older files, which read as empty).
/// * 5: the project carries a `mixer` and channels an `insert` (defaults for older files).
/// * 6: ten effect slots per mixer track (older files have four, the rest read as empty),
///   slot switches and mixes, colours, and mixer routing of Playlist tracks.
pub const FORMAT_VERSION: u32 = 6;

/// Upper bound on the size of a project file we are willing to parse (64 MiB).
pub const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;

/// Errors while reading or writing a project.
#[derive(Debug, Error)]
pub enum ProjectError {
    /// The text is not valid RON or does not match the schema.
    #[error("malformed project file: {0}")]
    Parse(String),
    /// The file was written by a newer Nomus.
    #[error("project format {found} is newer than supported version {FORMAT_VERSION}")]
    TooNew {
        /// Version found in the file.
        found: u32,
    },
    /// The file exceeds [`MAX_FILE_BYTES`].
    #[error("project file is too large")]
    TooLarge,
    /// Serialization failed (should not happen for valid projects).
    #[error("could not serialize project: {0}")]
    Serialize(String),
    /// Reading or writing the file failed.
    #[error("{path}: {source}")]
    Io {
        /// File involved.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> ProjectError + '_ {
    move |source| ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Writes `project` to `path` atomically: the data goes to a temporary file in the same
/// directory, is flushed to disk, then renamed over the target. A crash mid-save never
/// leaves a truncated project.
pub fn save(project: &Project, path: &Path) -> Result<(), ProjectError> {
    let text = to_string(project)?;
    // Never replace a good file with one that could not be opened again.
    check_size(text.len() as u64)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp).map_err(io_err(&tmp))?;
        f.write_all(text.as_bytes()).map_err(io_err(&tmp))?;
        f.sync_all().map_err(io_err(&tmp))?;
    }
    std::fs::rename(&tmp, path).map_err(io_err(path))
}

fn check_size(bytes: u64) -> Result<(), ProjectError> {
    if bytes > MAX_FILE_BYTES as u64 {
        return Err(ProjectError::TooLarge);
    }
    Ok(())
}

/// Reads and validates a project from `path`.
pub fn load(path: &Path) -> Result<Project, ProjectError> {
    let meta = std::fs::metadata(path).map_err(io_err(path))?;
    check_size(meta.len())?;
    let text = std::fs::read_to_string(path).map_err(io_err(path))?;
    from_str(&text)
}

#[derive(Deserialize)]
struct VersionProbe {
    format_version: u32,
}

#[derive(Serialize, Deserialize)]
struct File {
    format_version: u32,
    project: Project,
}

/// Serializes `project` to pretty RON text in the current format.
pub fn to_string(project: &Project) -> Result<String, ProjectError> {
    let file = File {
        format_version: FORMAT_VERSION,
        project: project.clone(),
    };
    let cfg = ron::ser::PrettyConfig::new()
        .depth_limit(8)
        .indentor("  ".to_owned());
    ron::ser::to_string_pretty(&file, cfg).map_err(|e| ProjectError::Serialize(e.to_string()))
}

/// Parses a project from RON text, migrating older formats.
pub fn from_str(text: &str) -> Result<Project, ProjectError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(ProjectError::TooLarge);
    }
    let opts = ron::Options::default().with_recursion_limit(64);
    let probe: VersionProbe = opts
        .from_str(text)
        .map_err(|e| ProjectError::Parse(e.to_string()))?;
    let text = migrate(probe.format_version, text)?;
    let file: File = opts
        .from_str(&text)
        .map_err(|e| ProjectError::Parse(e.to_string()))?;
    validate(file.project)
}

/// Upgrades `text` from `version` to [`FORMAT_VERSION`].
///
/// Each future format bump adds one `vN -> vN+1` step here.
pub fn migrate(version: u32, text: &str) -> Result<String, ProjectError> {
    if version > FORMAT_VERSION {
        return Err(ProjectError::TooNew { found: version });
    }
    if version == 0 {
        return Err(ProjectError::Parse("unknown format version 0".to_owned()));
    }
    let mut version = version;
    let mut text = text.to_owned();
    while version < FORMAT_VERSION {
        text = match version {
            1 => v1_to_v2(&text),
            // v2 -> v3 added `Pattern::notes`, v3 -> v4 `Project::playlist`, v4 -> v5
            // `Project::mixer` and `Channel::insert`, v5 -> v6 more effect slots and mixer
            // and Playlist track settings; all have serde defaults, so the text parses
            // unchanged.
            2..=5 => text,
            _ => unreachable!("every version below FORMAT_VERSION has a step"),
        };
        version += 1;
    }
    Ok(replace_version(&text, FORMAT_VERSION))
}

/// Rewrites the first `format_version` value to `version`.
fn replace_version(text: &str, version: u32) -> String {
    let Some(start) = text.find("format_version") else {
        return text.to_owned();
    };
    let Some(colon) = text[start..].find(':').map(|c| start + c + 1) else {
        return text.to_owned();
    };
    let after = &text[colon..];
    let lead = after.len() - after.trim_start().len();
    let digits = after[lead..].bytes().take_while(u8::is_ascii_digit).count();
    format!(
        "{} {version}{}",
        &text[..colon],
        &text[colon + lead + digits..]
    )
}

/// v1 → v2: `instrument: Synth` (unit variant) becomes `instrument: Synth(())`, a synth
/// with default `SynthParams` (all its fields are `#[serde(default)]`).
fn v1_to_v2(text: &str) -> String {
    const KEY: &str = "instrument";
    let ws = |s: &str| s.len() - s.trim_start().len();
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text;
    while let Some(i) = rest.find(KEY) {
        out.push_str(&rest[..i + KEY.len()]);
        rest = &rest[i + KEY.len()..];
        let a = ws(rest);
        if !rest[a..].starts_with(':') {
            continue;
        }
        let b = a + 1 + ws(&rest[a + 1..]);
        if let Some(after) = rest[b..].strip_prefix("Synth") {
            let c = ws(after);
            if after[c..].starts_with(',') || after[c..].starts_with(')') {
                out.push_str(&rest[..b]);
                out.push_str("Synth(())");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Repairs or rejects semantically invalid data so the rest of Nomus can trust the model.
/// Whether an automation target still exists in a project with these channels.
fn target_exists(
    target: nomus_core::AutomationTarget,
    channel_ids: &[nomus_core::ChannelId],
) -> bool {
    use nomus_core::{AutomationTarget, PluginOwner};
    match target {
        AutomationTarget::ChannelVolume(id) | AutomationTarget::ChannelPan(id) => {
            channel_ids.contains(&id)
        }
        AutomationTarget::MixerVolume(t) => t <= nomus_core::MIXER_INSERTS,
        AutomationTarget::PluginParam { owner, .. } => match owner {
            PluginOwner::Channel(id) => channel_ids.contains(&id),
            PluginOwner::Slot { track, slot } => {
                track <= nomus_core::MIXER_INSERTS && usize::from(slot) < nomus_core::FX_SLOTS
            }
        },
    }
}

fn validate(mut p: Project) -> Result<Project, ProjectError> {
    use nomus_core::{MAX_BPM, MAX_STEPS, MIN_BPM, Step};
    let bad = |m: &str| Err(ProjectError::Parse(m.to_owned()));
    if p.patterns.is_empty() {
        return bad("project has no patterns");
    }
    if !p.bpm.is_finite() {
        return bad("tempo is not a number");
    }
    p.bpm = p.bpm.clamp(MIN_BPM, MAX_BPM);
    p.swing = if p.swing.is_finite() {
        p.swing.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut ids: Vec<u32> = p.channels.iter().map(|c| c.id.0).collect();
    ids.extend(p.patterns.iter().map(|x| x.id.0));
    ids.sort_unstable();
    if ids.windows(2).any(|w| w[0] == w[1]) {
        return bad("duplicate ids");
    }
    let max_id = ids.last().copied().unwrap_or(0);
    p.next_id = p.next_id.max(max_id.saturating_add(1));
    for c in &mut p.channels {
        c.volume = if c.volume.is_finite() {
            c.volume.clamp(0.0, 1.25)
        } else {
            0.8
        };
        c.pan = if c.pan.is_finite() {
            c.pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }
    let channel_ids: Vec<_> = p.channels.iter().map(|c| c.id).collect();
    for pat in &mut p.patterns {
        pat.length = pat.length.clamp(1, MAX_STEPS);
        pat.rows.retain(|r| channel_ids.contains(&r.channel));
        pat.rows.sort_by_key(|r| r.channel);
        pat.rows.dedup_by_key(|r| r.channel);
        for row in &mut pat.rows {
            row.steps.resize(pat.length as usize, Step::default());
            for s in &mut row.steps {
                s.velocity = s.velocity.clamp(1, 127);
            }
        }
        pat.notes.retain(|r| channel_ids.contains(&r.channel));
        pat.notes.sort_by_key(|r| r.channel);
        pat.notes.dedup_by_key(|r| r.channel);
        for row in &mut pat.notes {
            nomus_core::normalize_notes(&mut row.notes);
        }
        pat.notes.retain(|r| !r.notes.is_empty());
    }
    let defaults = nomus_core::Mixer::default();
    p.mixer.inserts.truncate(defaults.inserts.len());
    let have = p.mixer.inserts.len();
    p.mixer
        .inserts
        .extend(defaults.inserts.into_iter().skip(have));
    for t in &mut p.mixer.inserts {
        *t = t.clone().sanitized();
    }
    p.mixer.master = p.mixer.master.clone().sanitized();
    p.mixer.limiter_ceiling_db = if p.mixer.limiter_ceiling_db.is_finite() {
        p.mixer.limiter_ceiling_db.clamp(-24.0, 0.0)
    } else {
        -0.3
    };
    for c in &mut p.channels {
        if c.insert > nomus_core::MIXER_INSERTS {
            c.insert = 0;
        }
    }
    for t in &mut p.playlist.tracks {
        if t.insert > nomus_core::MIXER_INSERTS {
            t.insert = 0;
        }
    }
    let pattern_ids: Vec<_> = p.patterns.iter().map(|x| x.id).collect();
    let channel_ids: Vec<_> = p.channels.iter().map(|x| x.id).collect();
    p.playlist.clips.retain_mut(|c| match &mut c.source {
        nomus_core::ClipSource::Pattern(id) => pattern_ids.contains(id),
        nomus_core::ClipSource::Audio { .. } => true,
        nomus_core::ClipSource::Automation { target, points } => {
            nomus_core::normalize_points(points);
            target_exists(*target, &channel_ids)
        }
    });
    nomus_core::normalize_clips(&mut p.playlist.clips);
    if let Some((a, b)) = p.playlist.loop_region
        && a >= b
    {
        p.playlist.loop_region = None;
    }
    Ok(p)
}
