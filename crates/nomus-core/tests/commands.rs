//! Every command must be exactly reversible.

use nomus_core::{
    Channel, ChannelId, Clip, ClipSource, Color, Command, CoreError, DrumVoice, History,
    Instrument, Note, PatternId, Project, Step, SynthParams, TimeSignature,
};
use proptest::prelude::*;

/// An abstract edit that is turned into a concrete command against the current project.
#[derive(Debug, Clone)]
enum Op {
    Bpm(f32),
    Swing(f32),
    TimeSig(u8, u8),
    Toggle(usize, usize, u16),
    Velocity(usize, usize, u16, u8),
    Length(usize, u16),
    Rename(usize, String),
    Color(usize, u8, u8, u8),
    NewPattern,
    ClonePattern(usize),
    NewVariation(usize),
    RemovePattern(usize),
    AddChannel(usize),
    RemoveChannel(usize),
    Volume(usize, f32),
    Pan(usize, f32),
    Mute(usize, bool),
    Solo(usize, bool),
    Synth(usize, f32, f32),
    Notes(usize, usize, Vec<(u32, u32, u8, u8)>),
    Clips(Vec<(u16, u32, u32, usize)>),
    Loop(u32, u32),
    Route(usize, u8),
    Track(u8, f32, f32, bool, Option<usize>),
    MoveFx(u8, u8, u8),
    Ceiling(f32),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0.0f32..2000.0).prop_map(Op::Bpm),
        (-1.0f32..2.0).prop_map(Op::Swing),
        (0u8..9, 0u8..20).prop_map(|(a, b)| Op::TimeSig(a, b)),
        (0usize..8, 0usize..8, 0u16..40).prop_map(|(a, b, c)| Op::Toggle(a, b, c)),
        (0usize..8, 0usize..8, 0u16..40, any::<u8>())
            .prop_map(|(a, b, c, d)| Op::Velocity(a, b, c, d)),
        (0usize..8, 0u16..300).prop_map(|(a, b)| Op::Length(a, b)),
        (0usize..8, "[a-z]{0,8}").prop_map(|(a, b)| Op::Rename(a, b)),
        (0usize..8, any::<u8>(), any::<u8>(), any::<u8>())
            .prop_map(|(a, r, g, b)| Op::Color(a, r, g, b)),
        Just(Op::NewPattern),
        (0usize..8).prop_map(Op::ClonePattern),
        (0usize..8).prop_map(Op::NewVariation),
        (0usize..8).prop_map(Op::RemovePattern),
        (0usize..8).prop_map(Op::AddChannel),
        (0usize..8).prop_map(Op::RemoveChannel),
        (0usize..8, -1.0f32..2.0).prop_map(|(a, b)| Op::Volume(a, b)),
        (0usize..8, -2.0f32..2.0).prop_map(|(a, b)| Op::Pan(a, b)),
        (0usize..8, any::<bool>()).prop_map(|(a, b)| Op::Mute(a, b)),
        (0usize..8, any::<bool>()).prop_map(|(a, b)| Op::Solo(a, b)),
        (0usize..8, -100.0f32..30_000.0, -1.0f32..2.0).prop_map(|(a, c, r)| Op::Synth(a, c, r)),
        (
            0usize..8,
            0usize..8,
            prop::collection::vec((0u32..800, 0u32..200, any::<u8>(), any::<u8>()), 0..6)
        )
            .prop_map(|(a, b, n)| Op::Notes(a, b, n)),
        prop::collection::vec((0u16..20, 0u32..500, 0u32..100, 0usize..8), 0..6)
            .prop_map(Op::Clips),
        (0u32..100, 0u32..100).prop_map(|(a, b)| Op::Loop(a, b)),
        (0usize..8, 0u8..20).prop_map(|(a, b)| Op::Route(a, b)),
        (
            0u8..20,
            -1.0f32..2.0,
            -2.0f32..2.0,
            any::<bool>(),
            prop::option::of(0usize..4)
        )
            .prop_map(|(i, v, p, m, e)| Op::Track(i, v, p, m, e)),
        (0u8..18, 0u8..11, 0u8..11).prop_map(|(t, a, b)| Op::MoveFx(t, a, b)),
        (-40.0f32..10.0).prop_map(Op::Ceiling),
    ]
}

fn pid(p: &Project, i: usize) -> PatternId {
    p.patterns
        .get(i % p.patterns.len())
        .map_or(PatternId(9999), |x| x.id)
}

fn cid(p: &Project, i: usize) -> ChannelId {
    if p.channels.is_empty() {
        ChannelId(9999)
    } else {
        p.channels[i % p.channels.len()].id
    }
}

#[allow(clippy::too_many_lines)] // one arm per operation
fn to_command(p: &Project, op: Op) -> Result<Command, CoreError> {
    Ok(match op {
        Op::Bpm(b) => Command::SetBpm(b),
        Op::Swing(s) => Command::SetSwing(s),
        Op::TimeSig(n, d) => Command::SetTimeSignature(TimeSignature {
            numerator: n,
            denominator: d,
        }),
        Op::Toggle(a, b, i) => Command::toggle_step(p, pid(p, a), cid(p, b), i)?,
        Op::Velocity(a, b, i, v) => Command::SetStep {
            pattern: pid(p, a),
            channel: cid(p, b),
            index: i,
            step: Step {
                on: true,
                velocity: v,
            },
        },
        Op::Length(a, l) => Command::SetPatternLength {
            pattern: pid(p, a),
            length: l,
        },
        Op::Rename(a, n) => Command::RenamePattern {
            pattern: pid(p, a),
            name: n,
        },
        Op::Color(a, r, g, b) => Command::SetPatternColor {
            pattern: pid(p, a),
            color: Color(r, g, b),
        },
        Op::NewPattern => Command::new_pattern(p),
        Op::ClonePattern(a) => Command::clone_pattern(p, pid(p, a))?,
        Op::NewVariation(a) => Command::new_variation(p, pid(p, a))?,
        Op::RemovePattern(a) => Command::RemovePattern {
            pattern: pid(p, a),
            next_id: None,
        },
        Op::AddChannel(i) => Command::AddChannel {
            index: i,
            channel: Channel::new(
                ChannelId(p.next_id),
                "Synth",
                Instrument::Synth(SynthParams::default()),
            ),
            rows: Vec::new(),
            notes: Vec::new(),
        },
        Op::Notes(a, b, notes) => Command::SetNotes {
            pattern: pid(p, a),
            channel: cid(p, b),
            notes: notes
                .into_iter()
                .map(|(start, length, key, velocity)| Note {
                    start,
                    length,
                    key,
                    velocity,
                })
                .collect(),
        },
        Op::Clips(clips) => Command::SetClips(
            clips
                .into_iter()
                .map(|(track, start, length, a)| Clip {
                    track,
                    start,
                    length,
                    source: if a == 7 {
                        ClipSource::Audio {
                            path: "a.wav".into(),
                        }
                    } else {
                        ClipSource::Pattern(pid(p, a))
                    },
                    ..Default::default()
                })
                .collect(),
        ),
        Op::Loop(a, b) => Command::SetLoopRegion((a != b).then_some((a, b))),
        Op::Route(a, insert) => Command::SetChannelInsert {
            channel: cid(p, a),
            insert,
        },
        Op::Track(index, volume, pan, mute, effect) => {
            let mut track = nomus_core::MixerTrack::new("T");
            track.volume = volume;
            track.pan = pan;
            track.mute = mute;
            track.effects[1] = effect.map(|e| nomus_core::Effect::DEFAULTS[e].clone());
            Command::SetMixerTrack {
                index,
                track: Box::new(track),
            }
        }
        Op::MoveFx(track, from, to) => Command::MoveEffect { track, from, to },
        Op::Ceiling(db) => Command::SetLimiterCeiling(db),
        Op::RemoveChannel(a) => Command::RemoveChannel {
            channel: cid(p, a),
            next_id: None,
        },
        Op::Volume(a, v) => Command::SetChannelVolume {
            channel: cid(p, a),
            volume: v,
        },
        Op::Pan(a, v) => Command::SetChannelPan {
            channel: cid(p, a),
            pan: v,
        },
        Op::Mute(a, m) => Command::SetChannelMute {
            channel: cid(p, a),
            mute: m,
        },
        Op::Synth(a, cutoff, resonance) => Command::SetInstrument {
            channel: cid(p, a),
            instrument: Instrument::Synth(SynthParams {
                cutoff,
                resonance,
                ..SynthParams::default()
            }),
        },
        Op::Solo(a, s) => Command::SetChannelSolo {
            channel: cid(p, a),
            solo: s,
        },
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Applying a command then its inverse restores the exact previous state.
    #[test]
    fn every_command_is_reversible(ops in proptest::collection::vec(op(), 1..40)) {
        let mut project = Project::with_default_kit();
        for op in ops {
            let before = project.clone();
            let Ok(cmd) = to_command(&project, op) else { continue };
            if let Ok(inverse) = cmd.apply(&mut project) {
                let after = project.clone();
                let redo = inverse.apply(&mut project).expect("inverse must apply");
                prop_assert_eq!(&project, &before);
                redo.apply(&mut project).expect("redo must apply");
                prop_assert_eq!(&project, &after);
            } else {
                // A rejected command must leave the project untouched.
                prop_assert_eq!(&project, &before);
            }
        }
    }

    /// Undoing all of history returns to the initial project; redoing all returns to the end.
    #[test]
    fn history_round_trips(ops in proptest::collection::vec(op(), 1..40)) {
        let start = Project::with_default_kit();
        let mut project = start.clone();
        let mut history = History::new();
        for op in ops {
            if let Ok(cmd) = to_command(&project, op) {
                let _ = history.apply(&mut project, cmd);
            }
        }
        let end = project.clone();
        while history.undo(&mut project) {}
        prop_assert_eq!(&project, &start);
        while history.redo(&mut project) {}
        prop_assert_eq!(&project, &end);
    }
}

#[test]
fn toggle_creates_row_and_undo_removes_it() {
    let mut p = Project::with_default_kit();
    let mut h = History::new();
    let kick = p.channels[0].id;
    let pat = p.patterns[0].id;
    {
        let c = Command::toggle_step(&p, pat, kick, 0).unwrap();
        h.apply(&mut p, c)
    }
    .unwrap();
    assert!(p.patterns[0].step(kick, 0).on);
    assert_eq!(p.patterns[0].rows.len(), 1);
    assert!(h.undo(&mut p));
    assert!(p.patterns[0].rows.is_empty());
    assert!(h.redo(&mut p));
    assert!(p.patterns[0].step(kick, 0).on);
}

#[test]
fn solo_logic() {
    let mut p = Project::with_default_kit();
    assert!(p.is_audible(&p.channels[0]));
    p.channels[1].solo = true;
    assert!(!p.is_audible(&p.channels[0]));
    assert!(p.is_audible(&p.channels[1]));
    p.channels[1].mute = true;
    assert!(!p.is_audible(&p.channels[1]));
}

#[test]
fn rejects_bad_input() {
    let mut p = Project::with_default_kit();
    assert_eq!(
        Command::SetBpm(f32::NAN).apply(&mut p),
        Err(CoreError::NotFinite)
    );
    let only = p.patterns[0].id;
    assert_eq!(
        Command::RemovePattern {
            pattern: only,
            next_id: None
        }
        .apply(&mut p),
        Err(CoreError::LastPattern)
    );
    let kick = Channel::new(p.channels[0].id, "dup", Instrument::Drum(DrumVoice::Kick));
    assert!(matches!(
        Command::AddChannel {
            index: 0,
            channel: kick,
            rows: vec![],
            notes: vec![],
        }
        .apply(&mut p),
        Err(CoreError::DuplicateId(_))
    ));
}

#[test]
fn notes_are_normalized_and_removed_with_their_channel() {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let ch = p.channels[0].id;
    let n = |start, key| Note {
        start,
        length: 0,
        key,
        velocity: 0,
    };
    let mut h = History::new();
    h.apply(
        &mut p,
        Command::SetNotes {
            pattern: pat,
            channel: ch,
            notes: vec![n(48, 200), n(0, 60), n(0, 60)],
        },
    )
    .unwrap();
    let notes = p.pattern(pat).unwrap().notes(ch);
    assert_eq!(
        notes.len(),
        2,
        "duplicate at the same start and key removed"
    );
    assert_eq!((notes[0].start, notes[0].key), (0, 60));
    assert_eq!(
        (notes[1].key, notes[1].length, notes[1].velocity),
        (127, 1, 1)
    );
    let before = p.clone();
    h.apply(
        &mut p,
        Command::RemoveChannel {
            channel: ch,
            next_id: None,
        },
    )
    .unwrap();
    assert!(p.pattern(pat).unwrap().notes.is_empty());
    h.undo(&mut p);
    assert_eq!(p, before);
}

#[test]
fn variations_form_a_family_and_undo_cleanly() {
    let mut p = Project::new();
    let root = p.patterns[0].id;
    let name = p.patterns[0].name.clone();
    let other = Command::new_pattern(&p);
    let mut h = History::new();
    h.apply(&mut p, other).unwrap();
    let before = p.clone();

    let b = Command::new_variation(&p, root).unwrap();
    h.apply(&mut p, b).unwrap();
    assert_eq!(p.patterns[1].name, format!("{name} · B"));
    assert_eq!(p.patterns[1].variation_of, Some(root));
    let b = p.patterns[1].id;

    // A variation of a variation joins the same family, after its last member.
    let c = Command::new_variation(&p, b).unwrap();
    h.apply(&mut p, c).unwrap();
    assert_eq!(p.patterns[2].name, format!("{name} · C"));
    assert_eq!(p.patterns[2].variation_of, Some(root));
    let family = p.variations(b);
    assert_eq!(family, vec![root, b, p.patterns[2].id]);
    assert_eq!(p.variations(p.patterns[3].id).len(), 1, "unrelated pattern");

    // Removing the root keeps the rest together.
    h.apply(
        &mut p,
        Command::RemovePattern {
            pattern: root,
            next_id: None,
        },
    )
    .unwrap();
    assert_eq!(p.variations(b).len(), 2);

    h.undo(&mut p);
    h.undo(&mut p);
    h.undo(&mut p);
    assert_eq!(p, before);
}

#[test]
fn variation_labels_run_from_letters_to_numbers() {
    assert_eq!(nomus_core::variation_label(0), "A");
    assert_eq!(nomus_core::variation_label(25), "Z");
    assert_eq!(nomus_core::variation_label(26), "27");
}

#[test]
fn sends_are_sanitized_and_keep_buses_audible_under_solo() {
    use nomus_core::{MAX_SENDS, TrackSend};
    let mut p = Project::new();
    let mut t = p.mixer.inserts[0].clone();
    t.sends = vec![
        TrackSend { to: 2, level: 2.0 },
        TrackSend { to: 2, level: 0.5 },
        TrackSend { to: 0, level: 0.5 },
        TrackSend {
            to: 3,
            level: f32::NAN,
        },
        TrackSend { to: 4, level: 0.1 },
        TrackSend { to: 5, level: 0.1 },
        TrackSend { to: 6, level: 0.1 },
    ];
    t.solo = true;
    Command::SetMixerTrack {
        index: 1,
        track: Box::new(t),
    }
    .apply(&mut p)
    .unwrap();
    let sends = &p.mixer.inserts[0].sends;
    assert_eq!(sends.len(), MAX_SENDS);
    assert_eq!(
        sends.iter().map(|s| (s.to, s.level)).collect::<Vec<_>>(),
        vec![(2, 1.0), (3, 0.0), (4, 0.1), (5, 0.1)]
    );
    // Insert 1 is soloed: the bus it feeds (2) stays audible, a silent send (3) and an
    // unrelated insert (7) do not.
    let a = p.mixer.audibility();
    assert!(a[1] && a[2] && !a[3] && !a[7]);
}

#[test]
fn moving_an_effect_keeps_its_settings_and_automation() {
    use nomus_core::{
        AutomationPoint, AutomationTarget, Effect, FX_SLOTS, PluginOwner, SlotSettings,
    };
    let plugin = |name: &str| {
        Some(Effect::Plugin {
            id: "org.example.tune".into(),
            name: name.into(),
            state: None,
        })
    };
    let mut p = Project::new();
    let mut t = p.mixer.inserts[1].clone();
    t.set_effect(0, plugin("A"));
    t.set_effect(1, plugin("B"));
    t.set_effect(2, Some(Effect::DEFAULTS[3].clone()));
    t.slots[0].off = true;
    t.slots[1].mix = 0.5;
    Command::SetMixerTrack {
        index: 2,
        track: Box::new(t),
    }
    .apply(&mut p)
    .unwrap();
    let uids = p.mixer.inserts[1].slots.map(|s| s.uid);
    assert!(uids[0] != 0 && uids[1] != 0 && uids[0] != uids[1]);
    assert_eq!(uids[2], 0, "built-in effects need none");
    let clip = |track, slot| Clip {
        track: u16::from(slot),
        length: 16,
        source: ClipSource::Automation {
            target: AutomationTarget::PluginParam {
                owner: PluginOwner::Slot { track, slot },
                param: 7,
            },
            points: vec![AutomationPoint { tick: 0, value: 1 }],
        },
        ..Default::default()
    };
    p.playlist.clips = vec![clip(2, 0), clip(2, 1), clip(3, 2)];

    let before = p.clone();
    let mut h = History::new();
    let go = |from, to| Command::MoveEffect { track: 2, from, to };
    h.apply(&mut p, go(0, 2)).unwrap();
    let t = &p.mixer.inserts[1];
    let names: Vec<_> = t.effects.iter().flatten().map(Effect::name).collect();
    assert_eq!(names, ["B", "Reverb", "A"]);
    assert!(t.slots[2].off && t.slots[2].uid == uids[0]);
    assert_eq!(t.slots[0].mix, 0.5);
    let slots: Vec<_> = p
        .playlist
        .clips
        .iter()
        .map(|c| match &c.source {
            ClipSource::Automation {
                target:
                    AutomationTarget::PluginParam {
                        owner: PluginOwner::Slot { slot, .. },
                        ..
                    },
                ..
            } => *slot,
            _ => panic!("not automation"),
        })
        .collect();
    assert_eq!(slots, [2, 0, 2], "other tracks are left alone");
    h.undo(&mut p);
    assert_eq!(p, before);
    assert_eq!(
        go(0, FX_SLOTS as u8).apply(&mut p),
        Err(CoreError::OutOfRange(FX_SLOTS as u32))
    );
    // Emptying a slot forgets its switch and mix.
    let mut t = p.mixer.inserts[1].clone();
    t.effects[0] = None;
    assert_eq!(t.sanitized().slots[0], SlotSettings::default());
}

/// Audio clips as (start, length, offset) in ticks, retimed from 120 BPM to `bpm`.
fn retimed(clips: &[(u64, u64, u64)], bpm: f32) -> Vec<(u64, u64, u64)> {
    let clips: Vec<Clip> = clips
        .iter()
        .map(|&(start, length, offset)| {
            let mut c = Clip::new(
                0,
                0,
                1,
                ClipSource::Audio {
                    path: "voice.wav".into(),
                },
            );
            c.place(start, length, offset);
            c
        })
        .collect();
    nomus_core::retime_clips(&clips, 120.0, bpm)
        .iter()
        .map(|c| (c.start_tick(), c.length_ticks(), c.offset_ticks()))
        .collect()
}

#[test]
fn tempo_changes_do_not_cut_audio() {
    // A clip keeps its start and its length in seconds.
    assert_eq!(retimed(&[(384, 384, 96)], 150.0), [(384, 480, 120)]);
    // The pieces of a cut take stay joined and play on without a jump.
    assert_eq!(
        retimed(&[(384, 100, 0), (484, 200, 100)], 150.0),
        [(384, 125, 0), (509, 250, 125)]
    );
    // A rearranged beat stays on the grid, each piece starting on the same sound; only
    // the last one, with nothing after it, changes length.
    assert_eq!(
        retimed(&[(0, 96, 192), (96, 96, 0)], 150.0),
        [(0, 96, 240), (96, 120, 0)]
    );
    // Patterns do not change.
    let pattern = Clip::new(0, 4, 16, ClipSource::Pattern(PatternId(1)));
    assert_eq!(
        nomus_core::retime_clips(std::slice::from_ref(&pattern), 120.0, 150.0),
        [pattern]
    );
}
