//! Serialization snapshots and round trips.

use nomus_core::{Command, History, Project};
use nomus_project::{FORMAT_VERSION, ProjectError, from_str, load, save, to_string};

fn demo() -> Project {
    let mut p = Project::with_default_kit();
    "Snapshot".clone_into(&mut p.name);
    let mut h = History::new();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    let hat = p.channels[2].id;
    for i in [0, 4, 8, 12] {
        {
            let c = Command::toggle_step(&p, pat, kick, i).unwrap();
            h.apply(&mut p, c)
        }
        .unwrap();
    }
    {
        let c = Command::toggle_step(&p, pat, hat, 2).unwrap();
        h.apply(&mut p, c)
    }
    .unwrap();
    h.apply(
        &mut p,
        Command::SetNotes {
            pattern: pat,
            channel: kick,
            notes: vec![nomus_core::Note {
                start: 0,
                length: 24,
                key: 60,
                velocity: 100,
            }],
        },
    )
    .unwrap();
    h.apply(
        &mut p,
        Command::SetClips(vec![nomus_core::Clip {
            track: 0,
            start: 0,
            length: 32,
            source: nomus_core::ClipSource::Pattern(pat),
            ..Default::default()
        }]),
    )
    .unwrap();
    p
}

#[test]
fn snapshot_current_format() {
    insta::assert_snapshot!(to_string(&demo()).unwrap());
}

#[test]
fn round_trip() {
    let p = demo();
    assert_eq!(from_str(&to_string(&p).unwrap()).unwrap(), p);
}

#[test]
fn rejects_newer_versions() {
    let text = to_string(&demo()).unwrap().replace(
        &format!("format_version: {FORMAT_VERSION}"),
        "format_version: 999",
    );
    assert!(matches!(
        from_str(&text),
        Err(ProjectError::TooNew { found: 999 })
    ));
}

#[test]
fn garbage_is_an_error_not_a_panic() {
    for s in [
        "",
        "(",
        "()",
        "(format_version: 1)",
        "[[[[[[[[[[",
        "\u{0}",
        "(format_version: -1)",
    ] {
        assert!(from_str(s).is_err(), "{s:?}");
    }
}

proptest::proptest! {
    #[test]
    fn never_panics(s in "\\PC*") {
        let _ = from_str(&s);
    }
}

#[test]
fn save_and_load_files_atomically() {
    let dir = std::env::temp_dir().join(format!("nomus-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("beat.nomus");
    let p = demo();
    save(&p, &path).unwrap();
    assert!(
        !dir.join("beat.nomus.tmp").exists(),
        "temporary file is renamed away"
    );
    assert_eq!(load(&path).unwrap(), p);
    assert!(matches!(
        load(&dir.join("missing.nomus")),
        Err(ProjectError::Io { .. })
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn migrates_v1_synth_channels() {
    let v1 = r#"(
  format_version: 1,
  project: (
    name: "Old",
    bpm: 128.0,
    time_signature: (numerator: 4, denominator: 4),
    swing: 0.0,
    channels: [
      (id: (1), name: "Lead", instrument: Synth, volume: 0.8, pan: 0.0, mute: false, solo: false),
      (id: (2), name: "Kick", instrument: Drum(Kick), volume: 0.8, pan: 0.0, mute: false, solo: false),
    ],
    patterns: [(id: (0), name: "P", color: (0, 0, 0), length: 16, rows: [])],
    next_id: 3,
  ),
)"#;
    let p = from_str(v1).unwrap();
    let synth = nomus_core::Instrument::Synth(nomus_core::SynthParams::default());
    assert_eq!(p.channels[0].instrument, synth);
    assert_eq!(p.bpm, 128.0);
    assert!(
        to_string(&p)
            .unwrap()
            .contains(&format!("format_version: {FORMAT_VERSION}"))
    );
}

#[test]
fn v2_files_without_notes_still_load() {
    let v3 = to_string(&demo()).unwrap();
    // Strip the notes the way a v2 writer would have produced the file.
    let start = v3.find("notes: [").unwrap();
    let mut depth = 0;
    let mut end = start;
    for (i, ch) in v3[start..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = start + i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let v2 = format!("{}{}", &v3[..start], v3[end..].trim_start_matches(','))
        .replace("format_version: 6", "format_version: 2");
    let p = from_str(&v2).unwrap();
    assert!(p.patterns[0].notes.is_empty());
}

#[test]
fn plugin_channels_keep_their_state_as_base64() {
    use nomus_core::{Channel, ChannelId, Instrument, PluginState};
    let mut p = nomus_core::Project::new();
    let plugin = |state| Instrument::Plugin {
        id: "org.example.synth".into(),
        name: "Synth".into(),
        state,
    };
    p.channels.push(Channel::new(
        ChannelId(900),
        "With state",
        plugin(Some(PluginState(vec![0, 1, 2, 255]))),
    ));
    p.channels
        .push(Channel::new(ChannelId(901), "Without", plugin(None)));
    let text = nomus_project::to_string(&p).unwrap();
    assert!(text.contains("\"AAEC/w==\""), "{text}");
    assert_eq!(
        text.matches("state:").count(),
        1,
        "no state field when empty"
    );
    let back = nomus_project::from_str(&text).unwrap();
    assert_eq!(back.channels, p.channels);
}

#[test]
fn effect_plugins_round_trip_with_their_state() {
    use nomus_core::{Effect, PluginState};
    let mut p = nomus_core::Project::new();
    let t = &mut p.mixer.inserts[2];
    t.set_effect(
        0,
        Some(Effect::Plugin {
            id: "org.example.verb".into(),
            name: "Verb".into(),
            state: Some(PluginState(vec![9, 8, 7])),
        }),
    );
    t.set_effect(9, Some(Effect::DEFAULTS[1].clone()));
    t.slots[0].off = true;
    t.slots[9].mix = 0.25;
    t.fx_off = true;
    t.color = Some(nomus_core::Color::PULSE);
    let text = nomus_project::to_string(&p).unwrap();
    assert!(text.contains("org.example.verb"), "{text}");
    let back = nomus_project::from_str(&text).unwrap();
    assert_eq!(back.mixer, p.mixer);
}

#[test]
fn plugin_parameter_automation_round_trips() {
    use nomus_core::{AutomationPoint, AutomationTarget, Clip, ClipSource, PluginOwner};
    let mut p = nomus_core::Project::new();
    let clip = |owner| Clip {
        track: 0,
        start: 0,
        length: 16,
        source: ClipSource::Automation {
            target: AutomationTarget::PluginParam { owner, param: 42 },
            points: vec![AutomationPoint {
                tick: 0,
                value: 500,
            }],
        },
        ..Default::default()
    };
    p.playlist.clips = vec![
        clip(PluginOwner::Slot { track: 3, slot: 1 }),
        // Dropped on load: the slot does not exist.
        Clip {
            track: 1,
            ..clip(PluginOwner::Slot { track: 3, slot: 99 })
        },
    ];
    let text = nomus_project::to_string(&p).unwrap();
    let back = nomus_project::from_str(&text).unwrap();
    assert_eq!(back.playlist.clips, p.playlist.clips[..1]);
}

#[test]
fn automation_clips_round_trip_and_are_cleaned_on_load() {
    use nomus_core::{AutomationPoint, AutomationTarget, Clip, ClipSource};
    let mut p = nomus_core::Project::with_default_kit();
    let kick = p.channels[0].id;
    let auto = |target, points: Vec<(u32, u16)>| Clip {
        track: 1,
        start: 0,
        length: 16,
        source: ClipSource::Automation {
            target,
            points: points
                .into_iter()
                .map(|(tick, value)| AutomationPoint { tick, value })
                .collect(),
        },
        ..Default::default()
    };
    p.playlist.clips = vec![
        auto(
            AutomationTarget::ChannelVolume(kick),
            vec![(48, 2000), (0, 10), (48, 300)],
        ),
        auto(
            AutomationTarget::ChannelPan(nomus_core::ChannelId(9999)),
            vec![(0, 1)],
        ),
    ];
    let back = nomus_project::from_str(&nomus_project::to_string(&p).unwrap()).unwrap();
    assert_eq!(
        back.playlist.clips.len(),
        1,
        "clip of a missing channel dropped"
    );
    let ClipSource::Automation { points, .. } = &back.playlist.clips[0].source else {
        panic!("not automation");
    };
    let got: Vec<_> = points.iter().map(|p| (p.tick, p.value)).collect();
    assert_eq!(
        got,
        vec![(0, 10), (48, 300)],
        "sorted, clamped, last per tick kept"
    );
}

#[test]
fn four_slot_chains_of_older_projects_load() {
    use nomus_core::{Effect, MixerTrack, SlotSettings};
    let mut p = nomus_core::Project::new();
    p.mixer.inserts[0].effects[1] = Some(Effect::DEFAULTS[2].clone());
    p.mixer.inserts[0].effects[3] = Some(Effect::Plugin {
        id: "org.example.verb".into(),
        name: "Verb".into(),
        state: None,
    });
    let text = to_string(&p).unwrap();
    // The six slots version 6 added are the last six `None`s of every chain.
    let extra = ", None".repeat(6);
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let v5 = flat
        .replace(&format!("{extra})"), ")")
        .replace("format_version: 6", "format_version: 5");
    assert!(v5.len() < flat.len(), "{flat}");
    let back = from_str(&v5).unwrap();
    let t = &back.mixer.inserts[0];
    assert_eq!(t.effects, p.mixer.inserts[0].effects);
    assert_eq!(t.slots[1], SlotSettings::default());
    assert!(t.slot_active(3) && t.slots[3].uid != 0, "{:?}", t.slots[3]);
    assert_eq!(back.mixer.inserts[1], MixerTrack::new("Insert 2"));
}

#[test]
fn playlist_track_colour_and_insert_round_trip() {
    use nomus_core::{Color, PlaylistTrack};
    let mut p = nomus_core::Project::new();
    p.playlist.tracks = vec![
        PlaylistTrack {
            name: "Voz".into(),
            color: Some(Color::ION),
            insert: 3,
            ..Default::default()
        },
        PlaylistTrack {
            insert: 200,
            ..Default::default()
        },
    ];
    let back = from_str(&to_string(&p).unwrap()).unwrap();
    assert_eq!(back.playlist.tracks[0], p.playlist.tracks[0]);
    assert_eq!(back.playlist.tracks[1].insert, 0, "no such insert");
}

#[test]
fn pieces_cut_between_steps_round_trip() {
    use nomus_core::{Clip, ClipSource};
    let mut p = Project::with_default_kit();
    let whole = Clip::new(
        0,
        0,
        16,
        ClipSource::Audio {
            path: "a.wav".into(),
        },
    );
    let (a, b) = whole.split_at_tick(100).unwrap();
    p.playlist.clips = vec![a, b];
    let text = to_string(&p).unwrap();
    assert_eq!(from_str(&text).unwrap().playlist.clips, p.playlist.clips);
    // Whole-step clips are written as before.
    p.playlist.clips = vec![whole];
    assert!(!to_string(&p).unwrap().contains("fine"));
}
