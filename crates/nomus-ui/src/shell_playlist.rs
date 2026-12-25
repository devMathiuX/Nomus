//! The Playlist: pattern and audio clips on tracks, a loop region, and the
//! pattern/song transport mode.
//!
//! Editing follows FL Studio: a tool bar (draw, select, slice, mute, delete, with the
//! same keys P, E, C, T, D), right click deletes, Alt ignores the snap. Audio clips get
//! fade handles on their top corners, and the selection gets an inspector for gain,
//! fades and mute. Track headers carry mute, solo and record-arm switches.
//!
//! Clip gestures preview by applying [`Command::SetClips`] directly and commit one history
//! entry on release, like the Piano Roll.

use egui::{Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui};
use egui::{pos2, vec2};
use nomus_core::{Clip, ClipSource, Command, PLAYLIST_TRACKS, PlaylistTrack, TICKS_PER_STEP};
use nomus_engine::RenderPlan;

use super::Shell;
use super::mixer::{color_swatches, color32, insert_choices, insert_name};
use super::view::{ViewNav, ZoomRange};
use super::widgets::{self, Glyph};
use crate::i18n::tr;

/// Track row height.
const TRACK_H: f32 = 48.0;
/// Track header width.
const HEADER_W: f32 = 124.0;
/// Ruler height.
const RULER_H: f32 = 34.0;
/// Resize grab zone at a clip's edges.
const EDGE: f32 = 6.0;
/// Height of a clip's title bar (also where its fade handles sit).
const TITLE_H: f32 = 16.0;
/// Narrowest clip that shows fade handles.
const FADE_HANDLES_W: f32 = 24.0;
/// Closest together grid lines are drawn, in points.
const GRID_MIN_W: f32 = 6.0;
/// Empty bars shown after the song end, for room to drop clips.
const SPARE_BARS: u32 = 16;
/// Mouse and keyboard controls of the Playlist, as in FL Studio.
const MOUSE_HELP: &str = "Tools: P draw · E select · C slice · T mute · D delete\n\
Left click: place the selected pattern · drag a clip to move it, its edges to resize\n\
Audio clips: drag the small squares on the top corners to fade in and out\n\
Right click: delete a clip · right-drag: delete every clip you pass over\n\
Delete: delete the selection · Ctrl+D: duplicate it · Alt+M: mute it\n\
Ctrl + mouse wheel: zoom at the cursor · Page Up / Page Down: zoom\n\
Middle button drag: move the view · wheel: scroll tracks · Shift + wheel: scroll time\n\
Ruler: click or drag to set where playback and recording start · Ctrl + drag: loop region\n\
Slice: cuts on the finest lines you see, so zoom in to cut smaller · drag down: cut several tracks\n\
Alt: ignore the snap while placing, moving or cutting\n\
Home: back to the start · Shift+0: centre on the song position · Shift+4: show the whole song";
/// Horizontal zoom limits, in points per step.
const ZOOM: ZoomRange = ZoomRange {
    min: 1.5,
    max: 48.0,
    origin: HEADER_W,
};

/// What a left click does on the Playlist (FL Studio's tools).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tool {
    /// Place patterns, move and resize clips.
    #[default]
    Draw,
    /// Select clips (click, or drag a box).
    Select,
    /// Cut a clip in two where you click.
    Slice,
    /// Mute or unmute a clip.
    Mute,
    /// Delete clips.
    Delete,
}

impl Tool {
    const ALL: [(Self, Glyph, Key); 5] = [
        (Self::Draw, Glyph::Pencil, Key::P),
        (Self::Select, Glyph::Select, Key::E),
        (Self::Slice, Glyph::Slice, Key::C),
        (Self::Mute, Glyph::Mute, Key::T),
        (Self::Delete, Glyph::Erase, Key::D),
    ];

    fn tip(self) -> &'static str {
        tr(match self {
            Self::Draw => "Draw (P): click to place the selected pattern, drag clips to move them",
            Self::Select => "Select (E): click a clip to select it, drag to select several",
            Self::Slice => {
                "Slice (C): click where to cut, drag down to cut several tracks, Alt = cut anywhere"
            }
            Self::Mute => "Mute (T): click a clip to mute or unmute it",
            Self::Delete => "Delete (D): click or drag over clips to delete them",
        })
    }
}

/// The grid edits snap to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Snap {
    /// No snapping (audio moves freely, patterns by one step).
    None,
    /// A sixteenth-note step.
    Step,
    /// A beat.
    Beat,
    /// A bar.
    #[default]
    Bar,
}

impl Snap {
    const ALL: [Self; 4] = [Self::Bar, Self::Beat, Self::Step, Self::None];

    fn label(self) -> &'static str {
        tr(match self {
            Self::None => "None",
            Self::Step => "Step",
            Self::Beat => "Beat",
            Self::Bar => "Bar",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Move,
    /// The right edge.
    Resize,
    /// The left edge: trims the start of the clip's source.
    ResizeLeft,
    FadeIn,
    FadeOut,
    Loop,
    /// The song position marker, dragged along the ruler.
    Marker,
    /// A selection box (select tool).
    Rubber,
    /// A cut across tracks (slice tool).
    Slice,
}

/// Where on a clip the pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    Body,
    Left,
    Right,
    FadeIn,
    FadeOut,
}

#[derive(Debug, Clone)]
struct Drag {
    kind: DragKind,
    original: Vec<Clip>,
    index: usize,
    /// The other selected clips, moved along with it.
    others: Vec<usize>,
    origin: Pos2,
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent switches
pub(super) struct PlaylistState {
    /// Width of one step in points (zoom).
    step_w: f32,
    /// The grid edits snap to.
    snap: Snap,
    /// What a left click does.
    tool: Tool,
    /// Selected clips (by value: clip lists are re-sorted after every edit).
    selected: Vec<Clip>,
    drag: Option<Drag>,
    /// Open track header menu: track, position, and the name being typed.
    track_menu: Option<(u16, Pos2, String)>,
    /// Song position marker in steps (fractional: it moves freely). Playback starts
    /// here; recording starts at the step it is in. Click or drag the ruler.
    pub marker: f64,
    /// Step the running (or next) song playback started from.
    pub play_from: u32,
    /// Track new recordings go to (`None` = the first free one). Click a track name.
    pub record_track: Option<u16>,
    /// Play one bar of clicks before recording starts.
    pub count_in: bool,
    /// Zoom and pan state (Ctrl+wheel, middle-drag).
    nav: ViewNav,
    /// Clips as they were when an erase drag (right button or delete tool) began.
    erase: Option<Vec<Clip>>,
    /// Clips as they were when an inspector drag (gain, fades) began.
    inspect: Option<Vec<Clip>>,
}

impl Default for PlaylistState {
    fn default() -> Self {
        Self {
            step_w: 8.0,
            snap: Snap::Bar,
            tool: Tool::Draw,
            selected: Vec::new(),
            nav: ViewNav::default(),
            erase: None,
            inspect: None,
            drag: None,
            track_menu: None,
            marker: 0.0,
            play_from: 0,
            record_track: None,
            count_in: true,
        }
    }
}

/// Points per tick at `step_w` points per step.
fn tick_w(step_w: f32) -> f32 {
    step_w / TICKS_PER_STEP as f32
}

/// The finest grid line spacing visible at `step_w` points per step, in ticks: a quarter
/// step when zoomed in, up to a beat when zoomed out.
fn cut_grid(step_w: f32) -> u32 {
    let step = TICKS_PER_STEP;
    [step / 4, step / 2, step]
        .into_iter()
        .find(|t| *t as f32 * tick_w(step_w) >= GRID_MIN_W)
        .unwrap_or(step * 4)
}

/// The song tick a cut at `tick` lands on: the nearest line of a `grid`-tick grid
/// strictly inside `c` (`None` when it holds no line). Patterns are cut on steps.
fn cut_tick(c: &Clip, tick: u64, grid: u32) -> Option<u64> {
    let grid = u64::from(if c.is_fine() {
        grid.max(1)
    } else {
        grid.max(TICKS_PER_STEP)
    });
    let first = (c.start_tick() / grid + 1) * grid;
    let last = (c.end_tick().max(1) - 1) / grid * grid;
    (first <= last).then(|| ((tick + grid / 2) / grid * grid).clamp(first, last))
}

/// The cuts a slice at canvas position `x` makes on the tracks from `from` to `to`: the
/// top clip under `x` on each track, and the song tick it is cut at.
fn cuts_at(
    clips: &[Clip],
    visible: &[bool],
    step_w: f32,
    x: f32,
    (from, to): (u16, u16),
    grid: u32,
) -> Vec<(usize, u64)> {
    if x < HEADER_W {
        return Vec::new();
    }
    let tick = ((x - HEADER_W) / tick_w(step_w)).round() as u64;
    (from.min(to)..=from.max(to))
        .filter_map(|t| {
            let y = RULER_H + (f32::from(t) + 0.5) * TRACK_H;
            let (i, _) = hit(clips, visible, step_w, pos2(x, y))?;
            Some((i, cut_tick(&clips[i], tick, grid)?))
        })
        .collect()
}

fn hit(clips: &[Clip], visible: &[bool], step_w: f32, p: Pos2) -> Option<(usize, Zone)> {
    clips.iter().enumerate().rev().find_map(|(i, c)| {
        if !visible[i] {
            return None;
        }
        let r = clip_rect(c, step_w);
        if !r.contains(p) {
            return None;
        }
        if c.is_fine() && r.width() > FADE_HANDLES_W && p.y < r.top() + TITLE_H {
            let (fi, fo) = fade_handles(c, r, step_w);
            if (p.x - fi).abs() <= 6.0 {
                return Some((i, Zone::FadeIn));
            }
            if (p.x - fo).abs() <= 6.0 {
                return Some((i, Zone::FadeOut));
            }
        }
        // Small pieces keep a middle to grab.
        let edge = EDGE.min(r.width() / 4.0);
        let zone = if p.x >= r.right() - edge {
            Zone::Right
        } else if p.x <= r.left() + edge && r.width() > EDGE * 2.0 {
            Zone::Left
        } else {
            Zone::Body
        };
        Some((i, zone))
    })
}

/// X positions of an audio clip's fade-in and fade-out handles.
fn fade_handles(c: &Clip, r: Rect, step_w: f32) -> (f32, f32) {
    let tw = tick_w(step_w);
    let fi = (r.left() + c.fade_in as f32 * tw + 4.0).min(r.right() - 4.0);
    let fo = (r.right() - c.fade_out as f32 * tw - 4.0).max(r.left() + 4.0);
    (fi, fo)
}

fn clip_rect(c: &Clip, step_w: f32) -> Rect {
    Rect::from_min_max(
        pos2(
            HEADER_W + c.start_tick() as f32 * tick_w(step_w),
            RULER_H + f32::from(c.track) * TRACK_H + 2.0,
        ),
        pos2(
            HEADER_W + c.end_tick() as f32 * tick_w(step_w),
            RULER_H + f32::from(c.track + 1) * TRACK_H - 2.0,
        ),
    )
}

/// Rects of a track header's mute, solo and record-arm buttons (content coordinates,
/// header starting at `x`).
fn header_buttons(x: f32, track: u16) -> [Rect; 3] {
    let y = RULER_H + f32::from(track) * TRACK_H;
    let row = y + TRACK_H - 20.0;
    [
        Rect::from_min_size(pos2(x + 8.0, row), vec2(18.0, 14.0)),
        Rect::from_min_size(pos2(x + 30.0, row), vec2(18.0, 14.0)),
        Rect::from_center_size(
            pos2(x + HEADER_W - 16.0, y + TRACK_H / 2.0),
            vec2(16.0, 16.0),
        ),
    ]
}

/// Whether `a` and `b` are the same clip, ignoring gain, fades and mute.
fn same_place(a: &Clip, b: &Clip) -> bool {
    a.track == b.track
        && a.start == b.start
        && a.length == b.length
        && a.offset == b.offset
        && a.fine == b.fine
        && a.source == b.source
}

/// Ticks as seconds at `bpm`.
fn ticks_to_seconds(ticks: u32, bpm: f32) -> f64 {
    f64::from(ticks) / f64::from(TICKS_PER_STEP) * 15.0 / f64::from(bpm.max(1.0))
}

/// Seconds as ticks at `bpm`.
fn seconds_to_ticks(seconds: f64, bpm: f32) -> u32 {
    (seconds.max(0.0) * f64::from(bpm.max(1.0)) / 15.0 * f64::from(TICKS_PER_STEP)).round() as u32
}

impl Shell {
    /// The plan for the current transport mode, with samples resolved.
    pub(super) fn current_plan(&mut self) -> RenderPlan {
        let samples = self.sample_lookup();
        let lookup = |path: &str| samples.get(path).cloned();
        if self.song_mode {
            let range = self.song_range();
            RenderPlan::compile_song_range(&self.project, range, &lookup)
        } else {
            RenderPlan::compile_with(&self.project, self.pattern, &lookup)
        }
    }

    /// Steps of the Playlist the song plan covers: the loop region if one is set;
    /// otherwise from where playback started to the song end (to the engine's limit
    /// while recording, so a take never loops back).
    pub(super) fn song_range(&self) -> (u32, u32) {
        let recording = self.is_recording_audio();
        if let Some(region) = self.project.playlist.loop_region
            && !recording
        {
            return region;
        }
        let from = self.playlist.play_from;
        let bar = self.project.time_signature.steps_per_bar();
        let to = if recording {
            from.saturating_add(nomus_engine::MAX_SONG_STEPS)
        } else {
            self.project.song_length().max(from + bar)
        };
        (from, to)
    }

    /// Changes the tempo without cutting audio clips. A preview during a drag (always
    /// computed from the clips at its start, so rounding does not add up), else one edit.
    pub(super) fn set_tempo(&mut self, bpm: f32) {
        let (from, clips) = self
            .bpm_drag_start
            .as_ref()
            .map_or((self.project.bpm, &self.project.playlist.clips), |s| {
                (s.0, &s.1)
            });
        let cmd = Command::SetTempo {
            bpm,
            clips: nomus_core::retime_clips(clips, from, bpm),
        };
        if self.bpm_drag_start.is_some() {
            let _ = cmd.apply(&mut self.project);
            self.plan_dirty = true;
        } else {
            self.edit(cmd);
        }
        // The selection holds copies of the clips: drop those that changed.
        let clips = &self.project.playlist.clips;
        self.playlist.selected.retain(|c| clips.contains(c));
    }

    /// Song step the transport is at (the marker when stopped; `None` during a count-in).
    pub(super) fn song_step(&self, beat: f64) -> Option<f64> {
        if !(self.transport.playing && self.song_mode) {
            return Some(self.playlist.marker);
        }
        let steps = beat * 4.0;
        if steps < 0.0 {
            return None;
        }
        let (from, to) = self.song_range();
        let len = f64::from(to.saturating_sub(from).max(1));
        Some(f64::from(from) + steps.rem_euclid(len))
    }

    /// Moves the song position marker; restarts playback there if the song is playing.
    pub(super) fn set_marker(&mut self, step: f64) {
        self.playlist.marker = step.max(0.0);
        if self.is_recording_audio() {
            return;
        }
        self.playlist.play_from = self.playlist.marker.floor() as u32;
        self.plan_dirty = true;
        if self.transport.playing && self.song_mode {
            let now = self.frame_time;
            self.start_transport(now, 0);
        }
    }

    /// Seconds from the song start to `steps`, at the project tempo.
    pub(super) fn steps_to_seconds(&self, steps: f64) -> f64 {
        steps * 15.0 / f64::from(self.project.bpm.max(1.0))
    }

    /// Playlist zoom: points per step.
    pub(super) fn playlist_step_w(&self) -> f32 {
        self.playlist.step_w
    }

    /// Playlist row height.
    #[allow(clippy::unused_self)]
    pub(super) fn playlist_track_h(&self) -> f32 {
        TRACK_H
    }

    /// Canvas position (content coordinates) of `track` at `step`.
    pub(super) fn playlist_cell(&self, track: u16, step: u32) -> (f32, f32) {
        (
            HEADER_W + step as f32 * self.playlist.step_w,
            RULER_H + f32::from(track) * TRACK_H,
        )
    }

    pub(super) fn set_song_mode(&mut self, song: bool) {
        if song != self.song_mode {
            self.song_mode = song;
            self.plan_dirty = true;
        }
    }

    /// Pattern / song switch in the top bar (`L` toggles).
    pub(super) fn mode_toggle(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let toggle = super::plain_key(ui, Key::L);
        let mut song = self.song_mode ^ toggle;
        egui::Frame::new()
            .fill(p.bg_raised)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(2.0)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.horizontal(|ui| {
                    for (label, value) in [("PAT", false), ("SONG", true)] {
                        let on = song == value;
                        let text = RichText::new(label).size(11.0).color(if on {
                            p.on_accent
                        } else {
                            p.text_muted
                        });
                        let b = egui::Button::new(text)
                            .fill(if on { p.accent_pulse } else { p.bg_raised })
                            .min_size(vec2(40.0, 20.0));
                        if ui
                            .add(b)
                            .on_hover_text(tr("Play the pattern or the Playlist (L)"))
                            .clicked()
                        {
                            song = value;
                        }
                    }
                });
            });
        self.set_song_mode(song);
    }

    /// Places dropped audio files as clips: from `at` = (track, start) downwards, or at
    /// the song position marker on free tracks. Each clip is as long as its file. One undo step.
    pub(super) fn drop_audio_files(
        &mut self,
        paths: &[std::path::PathBuf],
        at: Option<(u16, u32)>,
    ) {
        let audio: Vec<&std::path::PathBuf> =
            paths.iter().filter(|p| self.is_audio_file(p)).collect();
        if audio.is_empty() {
            if !paths.is_empty() {
                self.notify(
                    crate::i18n::tr(
                        "Only audio files (wav, mp3, flac, ogg, aiff) can be dropped here",
                    ),
                    true,
                );
            }
            return;
        }
        let (first_track, start) = at.unwrap_or((0, self.playlist.marker.round() as u32));
        let steps_per_second = f64::from(self.project.bpm) / 60.0 * 4.0;
        let mut out = self.project.playlist.clips.clone();
        let mut failed = 0;
        for path in audio {
            let Some(sample) = self.sample(path) else {
                failed += 1;
                continue;
            };
            let length = ((f64::from(sample.seconds()) * steps_per_second).ceil() as u32).max(1);
            let end = start + length;
            let free = |t: u16| {
                !out.iter()
                    .any(|c| c.track == t && c.start < end && c.end() > start)
            };
            let track = (first_track..PLAYLIST_TRACKS)
                .chain(0..first_track)
                .find(|t| free(*t))
                .unwrap_or(first_track);
            out.push(Clip {
                track,
                start,
                length,
                source: ClipSource::Audio {
                    path: path.to_string_lossy().into_owned(),
                },
                ..Default::default()
            });
        }
        if out.len() != self.project.playlist.clips.len() {
            self.edit(Command::SetClips(out));
            self.set_song_mode(true);
        }
        if failed > 0 {
            tracing::warn!(failed, "dropped files could not be decoded");
        }
    }

    fn snap_steps(&self) -> u32 {
        match self.playlist.snap {
            Snap::None | Snap::Step => 1,
            Snap::Beat => 4,
            Snap::Bar => self.project.time_signature.steps_per_bar(),
        }
    }

    /// The snap for moving and resizing clips, in ticks (1 = free).
    fn snap_ticks(&self, alt: bool) -> u32 {
        if alt || self.playlist.snap == Snap::None {
            1
        } else {
            self.snap_steps() * TICKS_PER_STEP
        }
    }

    /// The grid cuts land on, in ticks: the finest lines in view, or the snap when that
    /// is finer (1 = free).
    fn slice_grid(&self, alt: bool) -> u32 {
        self.snap_ticks(alt).min(cut_grid(self.playlist.step_w))
    }

    /// Cuts clips in two at the given song ticks (one undo step) and selects the right
    /// parts.
    fn slice_clips(&mut self, cuts: &[(usize, u64)]) {
        let mut out = self.project.playlist.clips.clone();
        let mut gone = Vec::new();
        let mut parts = Vec::new();
        for &(i, at) in cuts {
            if let Some((a, b)) = out[i].split_at_tick(at) {
                gone.push(std::mem::replace(&mut out[i], a));
                parts.push(b);
            }
        }
        if parts.is_empty() {
            return;
        }
        out.extend(parts.iter().cloned());
        self.edit_clips(out, &|c| (!gone.contains(c)).then(|| c.clone()));
        self.playlist.selected.extend(parts);
    }

    /// Deletes clips as the pointer passes over them while `button` is held (FL Studio's
    /// right button, or the delete tool), as one undo step.
    fn erase_clips(
        &mut self,
        ui: &Ui,
        pointer: Option<Pos2>,
        viewport: Rect,
        visible: &[bool],
        button: egui::PointerButton,
    ) {
        let (pressed, down) = ui.input(|i| {
            (
                i.pointer.button_pressed(button),
                i.pointer.button_down(button),
            )
        });
        let in_tracks =
            |q: Pos2| q.y >= viewport.min.y + RULER_H && q.x >= viewport.min.x + HEADER_W;
        if pressed && pointer.is_some_and(in_tracks) {
            self.playlist.erase = Some(self.project.playlist.clips.clone());
        }
        if self.playlist.erase.is_none() {
            return;
        }
        if down {
            if let Some(q) = pointer.filter(|q| in_tracks(*q)) {
                let clips = self.project.playlist.clips.clone();
                let visible: Vec<bool> = if visible.len() == clips.len() {
                    visible.to_vec()
                } else {
                    vec![true; clips.len()]
                };
                if let Some((i, _)) = hit(&clips, &visible, self.playlist.step_w, q) {
                    let mut out = clips;
                    out.remove(i);
                    self.preview_clips(out);
                }
            }
        } else if let Some(original) = self.playlist.erase.take() {
            let erased = self.project.playlist.clips.clone();
            if erased != original {
                self.preview_clips(original);
                self.edit(Command::SetClips(erased));
            }
        }
    }

    fn preview_clips(&mut self, clips: Vec<Clip>) {
        let _ = Command::SetClips(clips).apply(&mut self.project);
        self.plan_dirty = true;
    }

    /// Replaces the clips with `out` as one undo step and keeps the selection pointing
    /// at the same clips: `map` gives each selected clip's new value (`None` = gone).
    fn edit_clips(&mut self, out: Vec<Clip>, map: &dyn Fn(&Clip) -> Option<Clip>) {
        self.playlist.selected = self.playlist.selected.iter().filter_map(map).collect();
        if out != self.project.playlist.clips {
            self.edit(Command::SetClips(out));
        }
    }

    /// Applies `change` to every selected clip (one undo step unless `preview`).
    fn change_selected(&mut self, preview: bool, change: &dyn Fn(&mut Clip)) {
        let selected = self.playlist.selected.clone();
        let mut out = self.project.playlist.clips.clone();
        let mut new_sel = Vec::with_capacity(selected.len());
        for c in &mut out {
            if selected.contains(c) {
                change(c);
                new_sel.push(c.clone());
            }
        }
        // The model clamps fades and gain: select what it will store.
        let mut stored = new_sel.clone();
        nomus_core::normalize_clips(&mut stored);
        self.playlist.selected = stored;
        if preview {
            self.preview_clips(out);
            self.playlist.selected = self
                .project
                .playlist
                .clips
                .iter()
                .filter(|c| new_sel.iter().any(|n| same_place(n, c)))
                .cloned()
                .collect();
        } else if out != self.project.playlist.clips {
            self.edit(Command::SetClips(out));
            self.playlist.selected = self
                .project
                .playlist
                .clips
                .iter()
                .filter(|c| new_sel.iter().any(|n| same_place(n, c)))
                .cloned()
                .collect();
        }
    }

    /// Cuts every selected clip under the song position marker in two.
    fn slice_selected_at_marker(&mut self) {
        let step = f64::from(TICKS_PER_STEP);
        let fine = (self.playlist.marker * step).round() as u64;
        let coarse = self.playlist.marker.round() as u64 * u64::from(TICKS_PER_STEP);
        let selected = self.playlist.selected.clone();
        let mut out = Vec::new();
        let mut new_sel = Vec::new();
        for c in &self.project.playlist.clips {
            let at = if c.is_fine() { fine } else { coarse };
            match (selected.contains(c), c.split_at_tick(at)) {
                (true, Some((a, b))) => {
                    new_sel.push(b.clone());
                    out.push(a);
                    out.push(b);
                }
                (sel, _) => {
                    if sel {
                        new_sel.push(c.clone());
                    }
                    out.push(c.clone());
                }
            }
        }
        if out.len() != self.project.playlist.clips.len() {
            self.edit(Command::SetClips(out));
            self.playlist.selected = new_sel;
        }
    }

    /// Copies the selected clips right after the selection (FL Studio's duplicate).
    fn duplicate_selected(&mut self) {
        let sel = &self.playlist.selected;
        let (Some(first), Some(last)) = (
            sel.iter().map(Clip::start_tick).min(),
            sel.iter().map(Clip::end_tick).max(),
        ) else {
            return;
        };
        let mut shift = last - first;
        if !sel.iter().all(Clip::is_fine) {
            shift = shift.next_multiple_of(u64::from(TICKS_PER_STEP));
        }
        let copies: Vec<Clip> = sel
            .iter()
            .map(|c| {
                let mut copy = c.clone();
                copy.place(c.start_tick() + shift, c.length_ticks(), c.offset_ticks());
                copy
            })
            .collect();
        let mut out = self.project.playlist.clips.clone();
        out.extend(copies.iter().cloned());
        self.edit(Command::SetClips(out));
        self.playlist.selected = copies;
    }

    fn delete_selected(&mut self) {
        let sel = std::mem::take(&mut self.playlist.selected);
        let out: Vec<Clip> = self
            .project
            .playlist
            .clips
            .iter()
            .filter(|c| !sel.contains(c))
            .cloned()
            .collect();
        if out.len() != self.project.playlist.clips.len() {
            self.edit(Command::SetClips(out));
        }
    }

    /// Tool keys and selection shortcuts, while the Playlist is shown.
    fn playlist_keys(&mut self, ui: &Ui) {
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        for (tool, _, key) in Tool::ALL {
            if super::plain_key(ui, key) {
                self.playlist.tool = tool;
            }
        }
        if self.playlist.selected.is_empty() {
            return;
        }
        let (delete, duplicate, mute, cut, escape) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::Delete)
                    || i.consume_key(egui::Modifiers::NONE, Key::Backspace),
                i.consume_key(egui::Modifiers::COMMAND, Key::D),
                i.consume_key(egui::Modifiers::ALT, Key::M),
                i.consume_key(egui::Modifiers::COMMAND, Key::K),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        if delete {
            self.delete_selected();
        }
        if duplicate {
            self.duplicate_selected();
        }
        if mute {
            let all = self.playlist.selected.iter().all(|c| c.muted);
            self.change_selected(false, &|c| c.muted = !all);
        }
        if cut {
            self.slice_selected_at_marker();
        }
        if escape {
            self.playlist.selected.clear();
        }
    }

    /// The Playlist tool bar: tools, snap, follow, zoom, help; then the selection's
    /// inspector or the recording status.
    fn playlist_toolbar(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (tool, glyph, _) in Tool::ALL {
                let on = self.playlist.tool == tool;
                if widgets::glyph_button(ui, &p, glyph, on, 26.0)
                    .on_hover_text(tool.tip())
                    .clicked()
                {
                    self.playlist.tool = tool;
                }
            }
            widgets::divider(ui, &p, 22.0);
            let snap = self.playlist.snap;
            // The magnet turns snapping off and back on (to the bar).
            let snapping = snap != Snap::None;
            if widgets::glyph_button(ui, &p, Glyph::Magnet, snapping, 26.0)
                .on_hover_text(tr("Snap: where clips land and how edits round"))
                .clicked()
            {
                self.playlist.snap = if snapping { Snap::None } else { Snap::Bar };
            }
            egui::ComboBox::from_id_salt("playlist_snap")
                .width(74.0)
                .selected_text(snap.label())
                .show_ui(ui, |ui| {
                    for s in Snap::ALL {
                        ui.selectable_value(&mut self.playlist.snap, s, s.label());
                    }
                })
                .response
                .on_hover_text(tr("Snap: where clips land and how edits round"));
            widgets::divider(ui, &p, 22.0);
            if widgets::glyph_button(ui, &p, Glyph::Follow, self.follow, 26.0)
                .on_hover_text(tr("Follow the playhead: the view scrolls with playback"))
                .clicked()
            {
                self.follow = !self.follow;
                self.keys.settings_changed = true;
            }
            ui.add_space(4.0);
            ui.spacing_mut().slider_width = 90.0;
            ui.add(
                egui::Slider::new(&mut self.playlist.step_w, ZOOM.min..=ZOOM.max)
                    .logarithmic(true)
                    .show_value(false),
            )
            .on_hover_text(tr("Zoom (Ctrl + mouse wheel)"));
            widgets::glyph_button(ui, &p, Glyph::Help, false, 22.0).on_hover_text(format!(
                "{}\n\n{}",
                tr("Mouse and keyboard"),
                tr(MOUSE_HELP)
            ));
            widgets::divider(ui, &p, 22.0);
            if self.playlist.selected.is_empty() {
                self.record_status(ui, beat);
            } else {
                self.clip_inspector(ui);
            }
        });
    }

    /// Gain, fades and mute of the selected clips, plus slice, duplicate and delete.
    #[allow(clippy::too_many_lines)] // one control per clip property
    fn clip_inspector(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let sel = self.playlist.selected.clone();
        let Some(first) = sel.first().cloned() else {
            return;
        };
        let bpm = self.project.bpm;
        let label = |ui: &mut Ui, t: &str| {
            ui.label(RichText::new(t).size(10.0).color(p.text_muted));
        };
        if sel.len() > 1 {
            ui.label(
                RichText::new(format!("{} {}", sel.len(), tr("clips selected")))
                    .size(11.0)
                    .color(p.text_primary),
            );
        }
        let audio = sel
            .iter()
            .any(|c| matches!(c.source, ClipSource::Audio { .. }));
        if audio {
            label(ui, tr("Gain"));
            let mut db = f32::from(first.gain) / 10.0;
            let r = ui
                .add(
                    egui::DragValue::new(&mut db)
                        .range(-60.0..=12.0)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" dB"),
                )
                .on_hover_text(tr("Clip gain in dB (drag, double-click = 0 dB)"));
            let reset = r.double_clicked();
            if r.changed() || reset {
                let g = if reset { 0 } else { (db * 10.0).round() as i16 };
                self.change_selected(true, &|c| c.gain = g);
            }
            self.inspector_gesture(&r);
            if reset && let Some(before) = self.playlist.inspect.take() {
                let after = self.project.playlist.clips.clone();
                self.preview_clips(before);
                self.edit(Command::SetClips(after));
            }
            for (name, tip, fade_in) in [
                (
                    "Fade in",
                    "Fade-in length (drag, or drag the clip's top-left corner)",
                    true,
                ),
                (
                    "Fade out",
                    "Fade-out length (drag, or drag the clip's top-right corner)",
                    false,
                ),
            ] {
                label(ui, tr(name));
                let ticks = if fade_in {
                    first.fade_in
                } else {
                    first.fade_out
                };
                let mut ms = ticks_to_seconds(ticks, bpm) * 1000.0;
                let r = ui
                    .add(
                        egui::DragValue::new(&mut ms)
                            .range(0.0..=60_000.0)
                            .speed(5.0)
                            .fixed_decimals(0)
                            .suffix(" ms"),
                    )
                    .on_hover_text(tr(tip));
                if r.changed() {
                    let t = seconds_to_ticks(ms / 1000.0, bpm);
                    if fade_in {
                        self.change_selected(true, &|c| c.fade_in = t);
                    } else {
                        self.change_selected(true, &|c| c.fade_out = t);
                    }
                }
                self.inspector_gesture(&r);
            }
        }
        let muted = sel.iter().all(|c| c.muted);
        if widgets::glyph_button(ui, &p, Glyph::Mute, muted, 24.0)
            .on_hover_text(tr("Mute the selected clips (Alt+M)"))
            .clicked()
        {
            self.change_selected(false, &|c| c.muted = !muted);
        }
        if widgets::glyph_button(ui, &p, Glyph::Slice, false, 24.0)
            .on_hover_text(tr("Cut the selected clips at the song position (Ctrl+K)"))
            .clicked()
        {
            self.slice_selected_at_marker();
        }
        if widgets::glyph_button(ui, &p, Glyph::Plus, false, 24.0)
            .on_hover_text(tr("Duplicate the selected clips after themselves (Ctrl+D)"))
            .clicked()
        {
            self.duplicate_selected();
        }
        if widgets::glyph_button(ui, &p, Glyph::Erase, false, 24.0)
            .on_hover_text(tr("Delete the selected clips (Delete)"))
            .clicked()
        {
            self.delete_selected();
        }
    }

    /// One undo step per inspector drag or typed value.
    fn inspector_gesture(&mut self, r: &egui::Response) {
        if (r.drag_started() || r.gained_focus()) && self.playlist.inspect.is_none() {
            self.playlist.inspect = Some(self.project.playlist.clips.clone());
        }
        if (r.drag_stopped() || r.lost_focus())
            && let Some(before) = self.playlist.inspect.take()
        {
            let after = self.project.playlist.clips.clone();
            if after != before {
                self.preview_clips(before);
                self.edit(Command::SetClips(after));
            }
        }
    }

    /// The Playlist tab.
    pub(super) fn playlist(&mut self, ui: &mut Ui, beat: f64) {
        let clips = self.project.playlist.clips.clone();
        // A selection that no longer exists (undo, another edit) is forgotten.
        self.playlist.selected.retain(|c| clips.contains(c));
        let visible: Vec<bool> = clips
            .iter()
            .map(|c| match &c.source {
                ClipSource::Pattern(id) => self.project.pattern(*id).is_some(),
                ClipSource::Audio { .. } | ClipSource::Automation { .. } => true,
            })
            .collect();
        let bar = self.project.time_signature.steps_per_bar();
        let song_len = self.project.song_length();
        self.playlist_keys(ui);
        self.playlist_toolbar(ui, beat);
        ui.add_space(6.0);
        let mut jump = self.playlist_navigation(ui, beat, song_len.max(bar));
        // Follow the playhead: when it leaves the view, turn the page so it sits near the
        // left edge again (FL Studio's "auto scrolling").
        let view_w = ui.available_width() - HEADER_W;
        if self.follow
            && jump.is_none()
            && self.transport.playing
            && self.song_mode
            && self.playlist.drag.is_none()
            && !ui.input(|i| i.pointer.middle_down())
            && let Some(at) = self.song_step(beat)
        {
            let x = at as f32 * self.playlist.step_w;
            let offset = self.playlist.nav.offset();
            if x < offset.x || x > offset.x + view_w - 24.0 {
                jump = Some(egui::vec2((x - view_w * 0.1).max(0.0), offset.y));
            }
        }
        // At least enough bars to fill the view, however far out it is zoomed.
        let fill = (ui.available_width() / self.playlist.step_w).ceil() as u32;
        let total_steps = (song_len + SPARE_BARS * bar).max(fill.div_ceil(bar) * bar);
        let step_w = self.playlist.step_w;
        let content = vec2(
            HEADER_W + total_steps as f32 * step_w,
            RULER_H + f32::from(PLAYLIST_TRACKS) * TRACK_H,
        );
        let mut area = egui::ScrollArea::both()
            .id_salt("playlist")
            .auto_shrink([false, false]);
        if let Some(offset) = jump {
            area = area.scroll_offset(offset);
        }
        let out = area.show_viewport(ui, |ui, viewport| {
            self.playlist_canvas(ui, viewport, content, &clips, &visible, beat);
        });
        self.playlist.nav.remember(out.state.clamped_offset());
    }

    /// FL Studio navigation: Ctrl+wheel and Page Up / Page Down zoom, middle-drag pans, Home moves
    /// the song position to the start, Shift+0 centres on it and Shift+4 fits the song.
    /// Returns the scroll offset to jump to.
    fn playlist_navigation(&mut self, ui: &Ui, beat: f64, song_len: u32) -> Option<egui::Vec2> {
        let view = ui.available_rect_before_wrap();
        let mut jump = self
            .playlist
            .nav
            .input(ui, view, &mut self.playlist.step_w, ZOOM);
        let keyboard_free = ui.memory(|m| m.focused().is_none());
        let (home, centre, fit) = ui.input(|i| {
            let shift = i.modifiers.shift_only();
            (
                keyboard_free && i.modifiers.is_none() && i.key_pressed(Key::Home),
                keyboard_free && shift && i.key_pressed(Key::Num0),
                keyboard_free && shift && i.key_pressed(Key::Num4),
            )
        });
        if home {
            self.set_marker(0.0);
        }
        let y = jump.unwrap_or(self.playlist.nav.offset()).y;
        if fit {
            self.playlist.step_w = ViewNav::fit(view.width(), song_len as f32, ZOOM);
            jump = Some(egui::vec2(0.0, y));
        }
        if centre || home {
            let at = if self.transport.playing && self.song_mode {
                self.song_step(beat).unwrap_or(self.playlist.marker)
            } else {
                self.playlist.marker
            };
            let x = HEADER_W + at as f32 * self.playlist.step_w - view.width() / 2.0;
            jump = Some(egui::vec2(x.max(0.0), y));
        }
        jump
    }

    #[allow(clippy::too_many_lines)] // one painter pass: ruler, tracks, clips, gestures
    fn playlist_canvas(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        content: egui::Vec2,
        clips: &[Clip],
        visible: &[bool],
        beat: f64,
    ) {
        let playhead = (self.transport.playing && self.song_mode).then(|| {
            let at = self
                .song_step(beat)
                .unwrap_or(f64::from(self.playlist.play_from));
            HEADER_W + at as f32 * self.playlist.step_w
        });
        let p = self.palette;
        let step_w = self.playlist.step_w;
        let tool = self.playlist.tool;
        let (resp, painter) = ui.allocate_painter(content, Sense::click_and_drag());
        let o = resp.rect.min.to_vec2();
        let bar = self.project.time_signature.steps_per_bar();
        // Holding Alt bypasses the snap, as in FL Studio.
        let alt = ui.input(|i| i.modifiers.alt);
        let snap = if alt { 1 } else { self.snap_steps() };
        let snap_ticks = self.snap_ticks(alt);
        let slice_grid = self.slice_grid(alt);
        let step_at = |x: f32| ((x - HEADER_W) / step_w).max(0.0) as u32;
        let snapped = |x: f32| (step_at(x) + snap / 2) / snap * snap;
        let floor_snapped = |x: f32| step_at(x) / snap * snap;

        // Audio files dragged in from the system: highlight the target, place on drop.
        let pointer_in = ui
            .input(|i| i.pointer.latest_pos())
            .filter(|q| resp.rect.contains(*q))
            .map(|q| q - o);
        let track_at = |q: Pos2| {
            ((q.y - RULER_H) / TRACK_H)
                .floor()
                .clamp(0.0, f32::from(PLAYLIST_TRACKS - 1)) as u16
        };
        // Drop targets are drawn over the clips, further down.
        let mut ghost = None;
        if ui.input(|i| !i.raw.hovered_files.is_empty())
            && let Some(q) = pointer_in
        {
            let y = RULER_H + f32::from(track_at(q)) * TRACK_H;
            let x = HEADER_W + floor_snapped(q.x) as f32 * step_w;
            ghost = Some(Rect::from_min_max(
                pos2(x, y + 2.0),
                pos2(x + bar as f32 * step_w, y + TRACK_H - 2.0),
            ));
        }
        // Files dragged from the browser: a ghost as long as the file, placed on release.
        if let Some(payload) = resp.dnd_hover_payload::<super::browser::DraggedSample>()
            && let Some(q) = pointer_in
        {
            let steps_per_second = f64::from(self.project.bpm) / 60.0 * 4.0;
            let length = self.sample(&payload.0).map_or(bar, |s| {
                ((f64::from(s.seconds()) * steps_per_second).ceil() as u32).max(1)
            });
            let y = RULER_H + f32::from(track_at(q)) * TRACK_H;
            let x = HEADER_W + floor_snapped(q.x) as f32 * step_w;
            ghost = Some(Rect::from_min_size(
                pos2(x, y + 2.0),
                vec2(length as f32 * step_w, TRACK_H - 4.0),
            ));
        }
        if let Some(payload) = resp.dnd_release_payload::<super::browser::DraggedSample>() {
            let at = pointer_in.map(|q| (track_at(q), floor_snapped(q.x)));
            self.drop_audio_files(std::slice::from_ref(&payload.0), at);
        }
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            let at = pointer_in.map(|q| (track_at(q), floor_snapped(q.x)));
            self.drop_audio_files(&dropped, at);
        }

        // Tracks (alternating, barely different rows guide the eye) and the grid: bar
        // lines stronger than beat lines, and those stronger than steps.
        let grid = |a: f32| {
            if p.dark {
                Color32::from_white_alpha((a * 255.0) as u8)
            } else {
                Color32::from_black_alpha((a * 255.0) as u8)
            }
        };
        for t in 0..PLAYLIST_TRACKS {
            let y = RULER_H + f32::from(t) * TRACK_H;
            let fill = if t % 2 == 0 {
                p.bg_base
            } else {
                p.bg_base.lerp_to_gamma(p.bg_surface, 0.45)
            };
            painter.rect_filled(
                Rect::from_min_max(pos2(HEADER_W, y), pos2(content.x, y + TRACK_H)).translate(o),
                CornerRadius::ZERO,
                fill,
            );
        }
        let first_bar = step_at(viewport.min.x) / bar;
        let last_bar = step_at(viewport.max.x) / bar + 1;
        let beat_lines = bar as f32 * step_w >= 48.0;
        let per_beat = self.project.time_signature.steps_per_beat();
        for b in first_bar..=last_bar {
            let x = HEADER_W + (b * bar) as f32 * step_w;
            painter.line_segment(
                [pos2(x, RULER_H) + o, pos2(x, content.y) + o],
                Stroke::new(1.0, grid(0.08)),
            );
            if beat_lines {
                for k in 1..bar / per_beat {
                    let bx = x + (k * per_beat) as f32 * step_w;
                    painter.line_segment(
                        [pos2(bx, RULER_H) + o, pos2(bx, content.y) + o],
                        Stroke::new(1.0, grid(0.045)),
                    );
                }
            }
            if step_w >= GRID_MIN_W * 2.0 {
                for k in (0..bar).filter(|k| k % 4 != 0) {
                    let sx = x + k as f32 * step_w;
                    painter.line_segment(
                        [pos2(sx, RULER_H) + o, pos2(sx, content.y) + o],
                        Stroke::new(1.0, grid(0.02)),
                    );
                }
            }
        }
        // Ruler band (sticky) with the loop region.
        let ruler = Rect::from_min_max(
            pos2(viewport.min.x, viewport.min.y),
            pos2(viewport.max.x, viewport.min.y + RULER_H),
        );
        painter.rect_filled(ruler.translate(o), CornerRadius::ZERO, p.bg_surface);
        painter.line_segment(
            [ruler.left_bottom() + o, ruler.right_bottom() + o],
            Stroke::new(1.0, p.line_subtle),
        );
        let region = match &self.playlist.drag {
            Some(d) if d.kind == DragKind::Loop => resp.interact_pointer_pos().map(|q| {
                let q = q - o;
                let (a, b) = (floor_snapped(d.origin.x), snapped(q.x));
                (a.min(b), a.max(b))
            }),
            _ => self.project.playlist.loop_region,
        };
        if let Some((a, b)) = region {
            let r = Rect::from_min_max(
                pos2(HEADER_W + a as f32 * step_w, ruler.top()),
                pos2(HEADER_W + b as f32 * step_w, ruler.bottom()),
            );
            painter.rect_filled(
                r.translate(o),
                CornerRadius::same(3),
                p.accent_pulse.gamma_multiply(0.3),
            );
            painter.rect_stroke(
                r.translate(o),
                CornerRadius::same(3),
                Stroke::new(1.0, p.accent_pulse),
                egui::StrokeKind::Inside,
            );
        }
        // Zoomed far out, label every 2nd, 4th, ... bar so the numbers never overlap.
        let label_every = label_stride(bar as f32 * step_w);
        for b in first_bar..=last_bar {
            let x = HEADER_W + (b * bar) as f32 * step_w;
            if b % label_every != 0 {
                continue;
            }
            painter.text(
                pos2(x + 6.0, viewport.min.y + 10.0) + o,
                Align2::LEFT_CENTER,
                format!("{}", b + 1),
                FontId::monospace(11.0),
                p.text_primary,
            );
            // The time under each bar number, so positions read in seconds too.
            painter.text(
                pos2(x + 6.0, viewport.min.y + 24.0) + o,
                Align2::LEFT_CENTER,
                super::format_time(self.steps_to_seconds(f64::from(b * bar)))
                    .trim_end_matches(".00")
                    .to_owned(),
                FontId::monospace(9.0),
                p.text_muted,
            );
            painter.line_segment(
                [
                    pos2(x, viewport.min.y + RULER_H - 8.0) + o,
                    pos2(x, viewport.min.y + RULER_H) + o,
                ],
                Stroke::new(1.0, p.text_muted),
            );
            // Beat ticks, while there is room for them.
            if label_every > 1 || bar as f32 * step_w < 24.0 {
                continue;
            }
            for k in 1..bar / per_beat {
                let tx = x + (k * per_beat) as f32 * step_w;
                painter.line_segment(
                    [
                        pos2(tx, viewport.min.y + RULER_H - 4.0) + o,
                        pos2(tx, viewport.min.y + RULER_H) + o,
                    ],
                    Stroke::new(1.0, p.line_subtle),
                );
            }
        }

        // Gestures (content coordinates).
        let pointer = resp.interact_pointer_pos().map(|q| q - o);
        let in_ruler = |q: Pos2| q.y < viewport.min.y + RULER_H;
        let in_header = |q: Pos2| q.x < viewport.min.x + HEADER_W;
        let command = ui.input(|i| i.modifiers.command);
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(press) = ui.input(|i| i.pointer.press_origin()).map(|q| q - o)
        {
            let start = |kind, index| Drag {
                kind,
                original: clips.to_vec(),
                index,
                others: Vec::new(),
                origin: press,
            };
            if in_ruler(press) {
                // FL Studio style: drag the ruler to move the song position, Ctrl-drag to
                // select a loop region.
                self.playlist.drag = Some(start(
                    if command {
                        DragKind::Loop
                    } else {
                        DragKind::Marker
                    },
                    0,
                ));
            } else if in_header(press) {
                // Header buttons act on click.
            } else if matches!(tool, Tool::Draw | Tool::Select)
                && let Some((i, zone)) = hit(clips, visible, step_w, press)
            {
                let kind = match zone {
                    Zone::Body => DragKind::Move,
                    Zone::Right => DragKind::Resize,
                    Zone::Left => DragKind::ResizeLeft,
                    Zone::FadeIn => DragKind::FadeIn,
                    Zone::FadeOut => DragKind::FadeOut,
                };
                if !self.playlist.selected.contains(&clips[i]) {
                    self.playlist.selected = vec![clips[i].clone()];
                }
                let mut drag = start(kind, i);
                if kind == DragKind::Move {
                    // The rest of the selection moves along.
                    let selected = &self.playlist.selected;
                    drag.others = (0..clips.len())
                        .filter(|k| *k != i && selected.contains(&clips[*k]))
                        .collect();
                }
                self.playlist.drag = Some(drag);
            } else if tool == Tool::Select {
                self.playlist.drag = Some(start(DragKind::Rubber, 0));
            } else if tool == Tool::Slice {
                self.playlist.drag = Some(start(DragKind::Slice, 0));
            }
        }
        let step_at_f = |x: f32| f64::from(((x - HEADER_W) / step_w).max(0.0));
        if let (Some(d), Some(q)) = (&self.playlist.drag, pointer)
            && d.kind == DragKind::Marker
        {
            // Follows the pointer smoothly; playback jumps there on release.
            self.playlist.marker = step_at_f(q.x);
        }
        let mut rubber = None;
        if let (Some(d), Some(q)) = (&self.playlist.drag, pointer)
            && d.kind == DragKind::Rubber
        {
            rubber = Some(Rect::from_two_pos(d.origin, q));
        }
        if let (Some(d), Some(q)) = (self.playlist.drag.clone(), pointer)
            && !matches!(
                d.kind,
                DragKind::Loop | DragKind::Marker | DragKind::Rubber | DragKind::Slice
            )
        {
            let moved = drag_result(&d, q, step_w, snap_ticks);
            if moved != clips {
                let dragged = std::iter::once(&d.index).chain(&d.others);
                let selected = dragged.map(|k| moved[*k].clone()).collect();
                self.preview_clips(moved);
                self.playlist.selected = selected;
            }
        }
        if resp.drag_stopped()
            && let Some(d) = self.playlist.drag.take()
        {
            match d.kind {
                DragKind::Marker => {
                    let at = self.playlist.marker;
                    self.set_marker(at);
                }
                DragKind::Loop => {
                    if let Some((a, b)) = region
                        && a < b
                    {
                        self.edit(Command::SetLoopRegion(Some((a, b))));
                    }
                }
                DragKind::Rubber => {
                    if let Some(r) = rubber {
                        let picked: Vec<Clip> = clips
                            .iter()
                            .zip(visible)
                            .filter(|(c, v)| **v && clip_rect(c, step_w).intersects(r))
                            .map(|(c, _)| c.clone())
                            .collect();
                        if command {
                            self.playlist.selected.extend(picked);
                        } else {
                            self.playlist.selected = picked;
                        }
                    }
                }
                DragKind::Slice => {
                    if let Some(q) = pointer {
                        let tracks = (track_at(d.origin), track_at(q));
                        self.slice_clips(&cuts_at(clips, visible, step_w, q.x, tracks, slice_grid));
                    }
                }
                _ => {
                    let moved = clips.to_vec();
                    self.preview_clips(d.original.clone());
                    if moved != d.original {
                        self.edit(Command::SetClips(moved));
                    }
                }
            }
        }
        self.track_menu(ui);
        if resp.secondary_clicked()
            && let Some(q) = pointer
            && in_header(q)
            && !in_ruler(q)
        {
            let name = self.project.playlist.track(track_at(q)).name;
            self.playlist.track_menu = Some((track_at(q), q + o, name));
            ui.ctx().request_repaint();
        }
        let clicked = resp.clicked().then_some(pointer).flatten();
        if let Some(q) = clicked
            && in_ruler(q)
            && !in_header(q)
        {
            // No snapping: the marker goes exactly where you click.
            self.set_marker(step_at_f(q.x));
        }
        if let Some(q) = clicked
            && in_header(q)
            && !in_ruler(q)
        {
            let t = track_at(q);
            let [mute, solo, arm] = header_buttons(viewport.min.x, t);
            let mut settings = self.project.playlist.track(t);
            if mute.expand(2.0).contains(q) {
                settings.mute = !settings.mute;
                self.edit(Command::SetPlaylistTrack { track: t, settings });
            } else if solo.expand(2.0).contains(q) {
                settings.solo = !settings.solo;
                self.edit(Command::SetPlaylistTrack { track: t, settings });
            } else if arm.expand(4.0).contains(q) || q.y < RULER_H + f32::from(t) * TRACK_H + 26.0 {
                self.playlist.record_track = (self.playlist.record_track != Some(t)).then_some(t);
            }
        }
        let on_clip = clicked
            .filter(|q| !in_ruler(*q) && !in_header(*q))
            .map(|q| (q, hit(clips, visible, step_w, q)));
        match (tool, on_clip) {
            (Tool::Draw | Tool::Select, Some((_, Some((i, _))))) => {
                let c = clips[i].clone();
                if command || tool == Tool::Select && ui.input(|i| i.modifiers.shift) {
                    if let Some(k) = self.playlist.selected.iter().position(|s| *s == c) {
                        self.playlist.selected.remove(k);
                    } else {
                        self.playlist.selected.push(c.clone());
                    }
                } else {
                    self.playlist.selected = vec![c.clone()];
                }
                if let ClipSource::Pattern(id) = c.source
                    && !ui.input(|i| i.modifiers.alt)
                {
                    self.pattern = id;
                }
            }
            (Tool::Draw, Some((q, None))) if self.project.pattern(self.pattern).is_some() => {
                let length = self
                    .project
                    .pattern(self.pattern)
                    .map_or(bar, |x| u32::from(x.length));
                let clip = Clip::new(
                    track_at(q),
                    floor_snapped(q.x),
                    length,
                    ClipSource::Pattern(self.pattern),
                );
                let mut out = clips.to_vec();
                out.push(clip.clone());
                self.edit(Command::SetClips(out));
                self.playlist.selected = vec![clip];
            }
            (Tool::Select, Some((_, None))) => self.playlist.selected.clear(),
            (Tool::Slice, Some((q, Some(_)))) => {
                let tracks = (track_at(q), track_at(q));
                self.slice_clips(&cuts_at(clips, visible, step_w, q.x, tracks, slice_grid));
            }
            (Tool::Mute, Some((_, Some((i, _))))) => {
                let mut out = clips.to_vec();
                out[i].muted = !out[i].muted;
                let (old, new) = (clips[i].clone(), out[i].clone());
                self.edit_clips(out, &|c| {
                    Some(if *c == old { new.clone() } else { c.clone() })
                });
            }
            _ => {}
        }
        if resp.clicked()
            && ui.input(|i| i.modifiers.alt)
            && let Some(q) = pointer
            && let Some((i, _)) = hit(clips, visible, step_w, q)
            && let ClipSource::Pattern(id) = clips[i].source
        {
            let family = self.project.variations(id);
            if family.len() > 1 {
                let at = family.iter().position(|x| *x == id).unwrap_or(0);
                let next = family[(at + 1) % family.len()];
                let mut out = clips.to_vec();
                out[i].source = ClipSource::Pattern(next);
                self.pattern = next;
                self.edit(Command::SetClips(out));
            }
        }
        if resp.double_clicked()
            && let Some(q) = pointer
            && let Some((i, _)) = hit(clips, visible, step_w, q)
            && matches!(clips[i].source, ClipSource::Automation { .. })
        {
            self.edit_automation_clip(clips[i].track, clips[i].start);
        }
        if resp.secondary_clicked()
            && let Some(q) = pointer
            && in_ruler(q)
            && self.project.playlist.loop_region.is_some()
        {
            self.edit(Command::SetLoopRegion(None));
        }
        self.erase_clips(
            ui,
            pointer_in,
            viewport,
            visible,
            egui::PointerButton::Secondary,
        );
        if tool == Tool::Delete {
            self.erase_clips(
                ui,
                pointer_in,
                viewport,
                visible,
                egui::PointerButton::Primary,
            );
        }

        // Clips (drawn from the current model, so gestures show at once).
        let clips_now = self.project.playlist.clips.clone();
        let painter = painter.with_clip_rect(
            Rect::from_min_max(
                pos2(viewport.min.x + HEADER_W, viewport.min.y + RULER_H),
                viewport.max,
            )
            .translate(o),
        );
        let hover = resp.hover_pos().map(|q| q - o);
        for c in &clips_now {
            let shown = match &c.source {
                ClipSource::Pattern(id) => self.project.pattern(*id).is_some(),
                _ => true,
            };
            if !shown {
                continue;
            }
            let r = clip_rect(c, step_w);
            if !r.intersects(viewport) {
                continue;
            }
            let selected = self.playlist.selected.contains(c);
            self.paint_clip(&painter, c, r, o, viewport, selected, hover);
        }
        self.paint_live_take(&painter, o, beat);
        if let Some(g) = ghost {
            painter.rect_filled(
                g.translate(o),
                CornerRadius::same(4),
                p.accent_ion.gamma_multiply(0.3),
            );
            painter.rect_stroke(
                g.translate(o),
                CornerRadius::same(4),
                Stroke::new(1.5, p.accent_ion),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(r) = rubber {
            painter.rect_filled(
                r.translate(o),
                CornerRadius::same(2),
                p.accent_pulse.gamma_multiply(0.15),
            );
            painter.rect_stroke(
                r.translate(o),
                CornerRadius::same(2),
                Stroke::new(1.0, p.accent_ion),
                egui::StrokeKind::Inside,
            );
        }
        // Slice tool: the lines a cut can land on, and a line where it will go.
        if tool == Tool::Slice
            && let Some(q) = pointer.or(hover)
            && !in_ruler(q)
            && !in_header(q)
        {
            let from = match &self.playlist.drag {
                Some(d) if d.kind == DragKind::Slice => track_at(d.origin),
                _ => track_at(q),
            };
            let shown = vec![true; clips_now.len()];
            let tracks = (from, track_at(q));
            let tw = tick_w(step_w);
            for (i, at) in cuts_at(&clips_now, &shown, step_w, q.x, tracks, slice_grid) {
                let c = &clips_now[i];
                let r = clip_rect(c, step_w);
                let lines = u64::from(slice_grid.max(if c.is_fine() { 1 } else { TICKS_PER_STEP }));
                if lines as f32 * tw >= GRID_MIN_W {
                    let left = ((viewport.min.x.max(r.left()) - HEADER_W).max(0.0) / tw) as u64;
                    let right = ((viewport.max.x.min(r.right()) - HEADER_W).max(0.0) / tw) as u64;
                    for k in left / lines + 1..=right / lines {
                        let x = HEADER_W + (k * lines) as f32 * tw;
                        painter.line_segment(
                            [pos2(x, r.top() + TITLE_H) + o, pos2(x, r.bottom()) + o],
                            Stroke::new(1.0, p.text_primary.gamma_multiply(0.18)),
                        );
                    }
                }
                let x = HEADER_W + at as f32 * tw;
                painter.line_segment(
                    [pos2(x, r.top()) + o, pos2(x, r.bottom()) + o],
                    Stroke::new(2.0, p.text_primary),
                );
            }
        }
        // Song position marker (where playback and recording start).
        let mx = HEADER_W + self.playlist.marker as f32 * step_w;
        let marker_drag = matches!(&self.playlist.drag, Some(d) if d.kind == DragKind::Marker);
        let ruler_hover = resp
            .hover_pos()
            .is_some_and(|q| (q - o).y < viewport.min.y + RULER_H);
        if !(self.transport.playing && self.song_mode) {
            painter.line_segment(
                [pos2(mx, viewport.min.y) + o, pos2(mx, viewport.max.y) + o],
                Stroke::new(1.5, p.state_play.gamma_multiply(0.8)),
            );
        }
        if let Some(x) = playhead {
            painter.line_segment(
                [pos2(x, viewport.min.y) + o, pos2(x, viewport.max.y) + o],
                Stroke::new(1.5, p.state_play),
            );
        }
        let top = viewport.min.y;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                pos2(mx - 6.0, top + RULER_H - 12.0) + o,
                pos2(mx + 6.0, top + RULER_H - 12.0) + o,
                pos2(mx, top + RULER_H) + o,
            ],
            p.state_play,
            Stroke::NONE,
        ));
        if marker_drag || ruler_hover {
            // The exact time of the marker (or of the pointer, before a click).
            let at = if marker_drag {
                self.playlist.marker
            } else {
                resp.hover_pos().map_or(0.0, |q| {
                    f64::from(((q.x - o.x - HEADER_W) / step_w).max(0.0))
                })
            };
            let x = HEADER_W + at as f32 * step_w;
            let galley = ui.painter().layout_no_wrap(
                super::format_time(self.steps_to_seconds(at)),
                FontId::monospace(11.0),
                Color32::WHITE,
            );
            let pos = pos2(x + 8.0, top + RULER_H + 4.0) + o;
            ui.painter().rect_filled(
                Rect::from_min_size(pos, galley.size()).expand2(vec2(5.0, 2.0)),
                CornerRadius::same(4),
                p.state_play.gamma_multiply(0.9),
            );
            ui.painter().galley(pos, galley, Color32::WHITE);
            if !marker_drag {
                ui.painter().line_segment(
                    [pos2(x, top) + o, pos2(x, top + RULER_H) + o],
                    Stroke::new(1.0, p.state_play.gamma_multiply(0.6)),
                );
            }
        }
        if self.transport.playing && self.song_mode && beat < 0.0 {
            let left = (-beat * 4.0 / f64::from(per_beat)).ceil() as u32;
            let galley = ui.painter().layout_no_wrap(
                format!("{}  {left}", tr("Count-in")),
                FontId::proportional(20.0),
                egui::Color32::WHITE,
            );
            let at = pos2(mx + 10.0, top + RULER_H + 8.0) + o;
            ui.painter().rect_filled(
                Rect::from_min_size(at, galley.size()).expand2(vec2(8.0, 4.0)),
                CornerRadius::same(6),
                p.state_clip,
            );
            ui.painter().galley(at, galley, egui::Color32::WHITE);
        }

        // Sticky track headers: name, mute, solo and record arm.
        self.paint_track_headers(ui, viewport, o, hover);
        let corner = Rect::from_min_size(viewport.min, vec2(HEADER_W - 2.0, RULER_H));
        ui.painter()
            .rect_filled(corner.translate(o), CornerRadius::ZERO, p.bg_surface);
        if let Some(q) = hover {
            let tip = if in_header(q) && !in_ruler(q) {
                let t = track_at(q);
                let [mute, solo, _] = header_buttons(viewport.min.x, t);
                Some(if mute.expand(2.0).contains(q) {
                    tr("Mute track")
                } else if solo.expand(2.0).contains(q) {
                    tr("Solo track (only soloed tracks are heard)")
                } else {
                    tr("Click: record onto this track · right-click: name, colour, mixer insert")
                })
            } else {
                None
            };
            if let Some(tip) = tip {
                resp.clone().on_hover_text(tip);
            }
            match hit(&clips_now, &vec![true; clips_now.len()], step_w, q).map(|h| h.1) {
                Some(Zone::Left | Zone::Right) if matches!(tool, Tool::Draw | Tool::Select) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                Some(Zone::FadeIn | Zone::FadeOut) if matches!(tool, Tool::Draw | Tool::Select) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
                }
                Some(_) if tool == Tool::Slice => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                Some(_) if matches!(tool, Tool::Mute | Tool::Delete) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                _ => {}
            }
        }
    }

    /// The menu of a track header: name, colour, and the mixer insert its audio feeds.
    fn track_menu(&mut self, ui: &Ui) {
        let Some((t, pos, mut name)) = self.playlist.track_menu.take() else {
            return;
        };
        let p = self.palette;
        let mut settings = self.project.playlist.track(t);
        let before = settings.clone();
        let mut open = true;
        egui::Popup::new(
            egui::Id::unique("track-menu"),
            ui.ctx().clone(),
            pos,
            ui.layer_id(),
        )
        .kind(egui::PopupKind::Menu)
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text(format!("{} {}", tr("Track"), t + 1))
                    .desired_width(150.0),
            );
            if r.lost_focus() {
                name.trim().clone_into(&mut settings.name);
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    ui.close();
                }
            }
            ui.add_space(4.0);
            if color_swatches(ui, &p, &mut settings.color) {
                ui.close();
            }
            ui.separator();
            let to = insert_name(&self.project, settings.insert);
            ui.menu_button(format!("{}: {to}", tr("Audio goes to")), |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        if let Some(i) = insert_choices(ui, &self.project, settings.insert) {
                            settings.insert = i;
                        }
                    });
            });
        });
        if open {
            self.playlist.track_menu = Some((t, pos, name));
        } else if settings.name == before.name {
            // Closed by a click elsewhere: keep what was typed.
            name.trim().clone_into(&mut settings.name);
        }
        if settings != before {
            self.edit(Command::SetPlaylistTrack { track: t, settings });
        }
    }

    /// Colour of Playlist track `t`: its own, or that of the insert its audio feeds.
    fn track_color(&self, t: u16) -> Option<Color32> {
        let settings = self.project.playlist.track(t);
        let insert = self
            .project
            .mixer
            .track(settings.insert)
            .filter(|_| settings.insert > 0);
        settings
            .color
            .or_else(|| insert.and_then(|i| i.color))
            .map(color32)
    }

    /// The sticky column of track headers.
    fn paint_track_headers(&self, ui: &Ui, viewport: Rect, o: egui::Vec2, hover: Option<Pos2>) {
        let p = self.palette;
        let painter = ui.painter().with_clip_rect(
            Rect::from_min_max(
                pos2(viewport.min.x, viewport.min.y + RULER_H),
                pos2(viewport.min.x + HEADER_W, viewport.max.y),
            )
            .translate(o),
        );
        for t in 0..PLAYLIST_TRACKS {
            let y = RULER_H + f32::from(t) * TRACK_H;
            let r =
                Rect::from_min_size(pos2(viewport.min.x, y), vec2(HEADER_W - 2.0, TRACK_H - 1.0));
            if !r.intersects(viewport) {
                continue;
            }
            let armed = self.playlist.record_track == Some(t);
            let settings: PlaylistTrack = self.project.playlist.track(t);
            let audible = self.project.playlist.track_audible(t);
            painter.rect_filled(r.translate(o), CornerRadius::ZERO, p.bg_raised);
            if let Some(c) = self.track_color(t) {
                let bar = Rect::from_min_size(r.min, vec2(5.0, r.height()));
                painter.rect_filled(r.translate(o), CornerRadius::ZERO, c.gamma_multiply(0.18));
                painter.rect_filled(bar.translate(o), CornerRadius::ZERO, c);
            }
            if armed {
                // A red bar on the left instead of tinting the whole header.
                painter.rect_filled(
                    Rect::from_min_size(r.min, vec2(3.0, r.height())).translate(o),
                    CornerRadius::ZERO,
                    p.state_clip,
                );
            }
            let name = if settings.name.is_empty() {
                format!("{} {}", tr("Track"), t + 1)
            } else {
                settings.name.clone()
            };
            painter.text(
                pos2(r.left() + 10.0, r.top() + 13.0) + o,
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(11.5),
                if audible {
                    p.text_primary
                } else {
                    p.text_muted
                },
            );
            let [mute, solo, arm] = header_buttons(viewport.min.x, t);
            if settings.insert > 0 {
                painter.text(
                    solo.right_center() + vec2(8.0, 0.0) + o,
                    Align2::LEFT_CENTER,
                    format!("> {}", settings.insert),
                    FontId::monospace(10.0),
                    p.text_muted,
                );
            }
            for (rect, label, on, color) in [
                (mute, "M", settings.mute, p.state_warn),
                (solo, "S", settings.solo, p.state_play),
            ] {
                let hovered = hover.is_some_and(|q| rect.contains(q));
                painter.rect_filled(
                    rect.translate(o),
                    CornerRadius::same(3),
                    if on {
                        color.gamma_multiply(0.85)
                    } else if hovered {
                        p.line_subtle
                    } else {
                        p.bg_surface
                    },
                );
                painter.text(
                    rect.center() + o,
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(10.0),
                    if on { p.bg_base } else { p.text_muted },
                );
            }
            let c = arm.center() + o;
            if armed {
                painter.circle_filled(c, 7.0, p.state_clip.gamma_multiply(0.25));
                painter.circle_filled(c, 4.5, p.state_clip);
            } else {
                painter.circle_stroke(c, 4.5, Stroke::new(1.2, p.text_muted.gamma_multiply(0.7)));
            }
        }
    }

    /// One clip: body, title bar, content (pattern repeats, waveform, curve), fades.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn paint_clip(
        &mut self,
        painter: &egui::Painter,
        c: &Clip,
        r: Rect,
        o: egui::Vec2,
        viewport: Rect,
        selected: bool,
        hover: Option<Pos2>,
    ) {
        let p = self.palette;
        let step_w = self.playlist.step_w;
        let audible = self.project.playlist.clip_audible(c);
        let (mut color, label) = match &c.source {
            ClipSource::Pattern(id) => {
                let pat = self.project.pattern(*id);
                let col = pat.map_or(p.accent_pulse, |x| {
                    Color32::from_rgb(x.color.0, x.color.1, x.color.2)
                });
                (col, pat.map(|x| x.name.clone()).unwrap_or_default())
            }
            ClipSource::Audio { path } => (
                self.track_color(c.track).unwrap_or(p.accent_ion),
                std::path::Path::new(path)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            ClipSource::Automation { target, .. } => (p.text_muted, self.automation_name(*target)),
        };
        if !audible {
            color = p.text_muted.gamma_multiply(0.6);
        }
        let rr = r.translate(o);
        painter.rect_filled(rr, CornerRadius::same(5), color.gamma_multiply(0.22));
        // Title bar.
        let title = Rect::from_min_max(rr.min, pos2(rr.right(), rr.top() + TITLE_H));
        painter.rect_filled(
            title,
            CornerRadius {
                nw: 5,
                ne: 5,
                sw: 0,
                se: 0,
            },
            color.gamma_multiply(0.55),
        );
        painter.rect_stroke(
            rr,
            CornerRadius::same(5),
            if selected {
                Stroke::new(1.5, p.text_primary)
            } else {
                Stroke::new(1.0, color.gamma_multiply(0.9))
            },
            egui::StrokeKind::Inside,
        );
        let body = Rect::from_min_max(pos2(r.left(), r.top() + TITLE_H), r.max);
        if let ClipSource::Automation { points, .. } = &c.source {
            super::automation::paint_curve(
                painter,
                body.translate(o).shrink2(vec2(1.0, 4.0)),
                c.length * TICKS_PER_STEP,
                points,
                if audible { p.accent_ion } else { color },
            );
        }
        // Pattern repeats.
        if let ClipSource::Pattern(id) = &c.source
            && let Some(pat) = self.project.pattern(*id)
        {
            let plen = u32::from(pat.length.max(1));
            let first = plen - c.offset % plen;
            let mut s = c.start + first;
            while s < c.end() {
                let x = HEADER_W + s as f32 * step_w;
                painter.line_segment(
                    [
                        pos2(x, body.top() + 3.0) + o,
                        pos2(x, body.bottom() - 3.0) + o,
                    ],
                    Stroke::new(1.0, color.gamma_multiply(0.6)),
                );
                s += plen;
            }
        }
        if let ClipSource::Audio { path } = &c.source {
            let resolved = self.resolve_sample_path(path);
            let bpm = self.project.bpm.max(1.0);
            if let Some(peaks) = self.peaks(&resolved) {
                let area = body.shrink2(vec2(1.0, 2.0));
                // Brighter than the clip body so it reads.
                let wave = if audible {
                    color.lerp_to_gamma(Color32::WHITE, 0.35)
                } else {
                    color
                };
                paint_waveform(
                    painter,
                    area.translate(o),
                    viewport.translate(o).x_range(),
                    &peaks,
                    15.0 / bpm / step_w,
                    c.offset_ticks() as f32 / TICKS_PER_STEP as f32 * 15.0 / bpm,
                    c.gain_linear().min(2.0),
                    wave,
                );
            }
            // Fades: a shaded wedge with its curve, and handles on the title bar.
            let tw = tick_w(step_w);
            let fi = c.fade_in as f32 * tw;
            let fo = c.fade_out as f32 * tw;
            let shade = p.bg_base.gamma_multiply(0.55);
            if fi > 0.5 {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(r.left(), body.top()) + o,
                        pos2(r.left() + fi, body.top()) + o,
                        pos2(r.left(), body.bottom()) + o,
                    ],
                    shade,
                    Stroke::NONE,
                ));
                painter.line_segment(
                    [
                        pos2(r.left(), body.bottom()) + o,
                        pos2(r.left() + fi, body.top()) + o,
                    ],
                    Stroke::new(1.2, p.text_primary.gamma_multiply(0.8)),
                );
            }
            if fo > 0.5 {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(r.right() - fo, body.top()) + o,
                        pos2(r.right(), body.top()) + o,
                        pos2(r.right(), body.bottom()) + o,
                    ],
                    shade,
                    Stroke::NONE,
                ));
                painter.line_segment(
                    [
                        pos2(r.right() - fo, body.top()) + o,
                        pos2(r.right(), body.bottom()) + o,
                    ],
                    Stroke::new(1.2, p.text_primary.gamma_multiply(0.8)),
                );
            }
            let hovered = hover.is_some_and(|q| r.contains(q));
            if (hovered || selected) && r.width() > FADE_HANDLES_W {
                let (hi, ho) = fade_handles(c, r, step_w);
                for x in [hi, ho] {
                    painter.rect_filled(
                        Rect::from_center_size(
                            pos2(x, r.top() + TITLE_H / 2.0) + o,
                            vec2(7.0, 7.0),
                        ),
                        CornerRadius::same(1),
                        p.text_primary,
                    );
                }
            }
        }
        // The name stays inside its clip, and in view when the clip starts left of it.
        let inside =
            painter.with_clip_rect(title.shrink2(vec2(3.0, 0.0)).intersect(painter.clip_rect()));
        let name_x = r.left().max(viewport.min.x + HEADER_W);
        let mut text = label;
        if c.muted {
            text = format!("{text} · {}", tr("Muted"));
        } else if c.gain != 0 && matches!(c.source, ClipSource::Audio { .. }) {
            text = format!("{text} · {:+.1} dB", f32::from(c.gain) / 10.0);
        }
        inside.text(
            pos2(name_x + 5.0, r.top() + TITLE_H / 2.0) + o,
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(11.0),
            if audible {
                Color32::WHITE
            } else {
                p.text_muted
            },
        );
    }
}

/// Draws an audio file's waveform in `area`, one bar per point, from the clip's left edge
/// (`seconds_per_point` maps points to time). Stops where the file ends, so the drawing
/// shows the real length of the audio.
/// Every how many bars the ruler labels a bar, so labels (about 48 points wide) fit.
fn label_stride(bar_w: f32) -> u32 {
    let mut stride = 1;
    while bar_w * (stride as f32) < 48.0 && stride < 1024 {
        stride *= 2;
    }
    stride
}

#[allow(clippy::too_many_arguments)]
fn paint_waveform(
    painter: &egui::Painter,
    area: Rect,
    visible: egui::Rangef,
    peaks: &[f32],
    seconds_per_point: f32,
    start_seconds: f32,
    gain: f32,
    color: egui::Color32,
) {
    let bins = super::browser::PEAK_BINS_PER_SECOND;
    let mid = area.center().y;
    let half = area.height() / 2.0;
    let from = area.left().max(visible.min).floor();
    let to = area.right().min(visible.max);
    let mut x = from;
    while x < to {
        let t = start_seconds + (x - area.left()) * seconds_per_point;
        let a = (t * bins) as usize;
        if a >= peaks.len() {
            break;
        }
        let b = (((t + seconds_per_point) * bins) as usize).clamp(a + 1, peaks.len());
        let peak = peaks[a..b].iter().fold(0.0f32, |m, v| m.max(*v));
        let h = (peak * gain * half).clamp(0.5, half);
        painter.line_segment(
            [pos2(x, mid - h), pos2(x, mid + h)],
            Stroke::new(1.0, color.gamma_multiply(0.9)),
        );
        x += 1.0;
    }
}

/// The clip list a move, resize or fade drag produces when the pointer is at `q`, with
/// positions rounded to `snap` ticks.
fn drag_result(d: &Drag, q: Pos2, step_w: f32, snap: u32) -> Vec<Clip> {
    let mut out = d.original.clone();
    let Some(c) = out.get_mut(d.index) else {
        return out;
    };
    let delta = ((q.x - d.origin.x) / tick_w(step_w)).round() as i64;
    let snap = i64::from(if c.is_fine() {
        snap.max(1)
    } else {
        snap.max(TICKS_PER_STEP)
    });
    let round = |v: i64| ((v + snap / 2).div_euclid(snap)) * snap;
    let (start, length, offset) = (
        c.start_tick().cast_signed(),
        c.length_ticks().cast_signed(),
        c.offset_ticks().cast_signed(),
    );
    match d.kind {
        DragKind::Move => {
            let group = || std::iter::once(&d.index).chain(&d.others);
            let clips = || group().filter_map(|k| d.original.get(*k));
            // The clip under the pointer snaps; the others keep their distance to it, and
            // the whole group stops where its first clip meets the edge.
            let first = clips().map(Clip::start_tick).min().unwrap_or(0);
            let shift = (round(start + delta) - start).max(-first.cast_signed());
            let top = clips().map(|c| i64::from(c.track)).min().unwrap_or(0);
            let bottom = clips().map(|c| i64::from(c.track)).max().unwrap_or(0);
            let dt = (((q.y - d.origin.y) / TRACK_H).round() as i64)
                .clamp(-top, i64::from(PLAYLIST_TRACKS - 1) - bottom);
            for k in group() {
                let Some(c) = out.get_mut(*k) else { continue };
                c.place(
                    (c.start_tick().cast_signed() + shift).max(0) as u64,
                    c.length_ticks(),
                    c.offset_ticks(),
                );
                c.track = (i64::from(c.track) + dt) as u16;
            }
        }
        DragKind::Resize => {
            let new = (round(start + length + delta) - start).max(snap.min(length));
            c.place(start as u64, new as u64, offset as u64);
        }
        DragKind::ResizeLeft => {
            // The start moves, the end stays; the source never starts before its own
            // beginning.
            let shortest = if c.is_fine() {
                1
            } else {
                i64::from(TICKS_PER_STEP)
            };
            let new = round(start + delta)
                .max(start - offset)
                .max(0)
                .min(start + length - shortest);
            let shift = new - start;
            c.place(new as u64, (length - shift) as u64, (offset + shift) as u64);
        }
        DragKind::FadeIn => {
            let total = length;
            c.fade_in =
                (i64::from(c.fade_in) + delta).clamp(0, total - i64::from(c.fade_out)) as u32;
        }
        DragKind::FadeOut => {
            let total = length;
            c.fade_out =
                (i64::from(c.fade_out) - delta).clamp(0, total - i64::from(c.fade_in)) as u32;
        }
        DragKind::Loop | DragKind::Marker | DragKind::Rubber | DragKind::Slice => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomus_core::PatternId;

    fn clip(start: u32, length: u32) -> Clip {
        Clip {
            track: 1,
            start,
            length,
            source: ClipSource::Pattern(PatternId(0)),
            ..Default::default()
        }
    }

    #[test]
    fn move_snaps_to_bars_and_changes_track() {
        let d = Drag {
            kind: DragKind::Move,
            original: vec![clip(16, 16)],
            index: 0,
            others: vec![],
            origin: pos2(HEADER_W + 20.0 * 8.0, RULER_H + TRACK_H * 1.5),
        };
        let q = pos2(HEADER_W + 30.0 * 8.0, RULER_H + TRACK_H * 3.5);
        let out = drag_result(&d, q, 8.0, 16 * TICKS_PER_STEP);
        assert_eq!((out[0].start, out[0].track), (32, 3));
    }

    #[test]
    fn selected_clips_move_together() {
        let bar = 16 * TICKS_PER_STEP;
        let mut original = vec![clip(16, 16), clip(20, 4), clip(64, 16)];
        original[1].track = 2;
        let d = Drag {
            kind: DragKind::Move,
            original,
            index: 0,
            others: vec![1],
            origin: pos2(HEADER_W + 20.0 * 8.0, RULER_H + TRACK_H * 1.5),
        };
        let at = |x: f32, track: f32| pos2(HEADER_W + x * 8.0, RULER_H + TRACK_H * track);
        let places = |q| -> Vec<_> {
            let out = drag_result(&d, q, 8.0, bar);
            out.iter().map(|c| (c.start, c.track)).collect()
        };
        assert_eq!(places(at(36.0, 3.5)), [(32, 3), (36, 4), (64, 1)]);
        // Against the corner, the group keeps its shape.
        assert_eq!(places(at(0.0, 0.0)), [(0, 0), (4, 1), (64, 1)]);
    }

    #[test]
    fn resize_keeps_one_snap_unit() {
        let d = Drag {
            kind: DragKind::Resize,
            original: vec![clip(0, 32)],
            index: 0,
            others: vec![],
            origin: pos2(HEADER_W + 32.0 * 8.0, RULER_H + 5.0),
        };
        let out = drag_result(&d, pos2(0.0, RULER_H + 5.0), 8.0, 16 * TICKS_PER_STEP);
        assert_eq!(out[0].length, 16);
        let out = drag_result(
            &d,
            pos2(HEADER_W + 60.0 * 8.0, RULER_H),
            8.0,
            16 * TICKS_PER_STEP,
        );
        assert_eq!(out[0].length, 64);
    }

    #[test]
    fn hit_respects_visibility_and_edges() {
        let clips = [clip(0, 16)];
        let mid = pos2(HEADER_W + 8.0 * 8.0, RULER_H + TRACK_H * 1.5);
        let edge = pos2(HEADER_W + 16.0 * 8.0 - 2.0, RULER_H + TRACK_H * 1.5);
        let left = pos2(HEADER_W + 2.0, RULER_H + TRACK_H * 1.5);
        assert_eq!(hit(&clips, &[true], 8.0, mid), Some((0, Zone::Body)));
        assert_eq!(hit(&clips, &[true], 8.0, edge), Some((0, Zone::Right)));
        assert_eq!(hit(&clips, &[true], 8.0, left), Some((0, Zone::Left)));
        assert_eq!(hit(&clips, &[false], 8.0, mid), None);
    }

    fn audio(start: u32, length: u32) -> Clip {
        Clip::new(
            1,
            start,
            length,
            ClipSource::Audio {
                path: "a.wav".into(),
            },
        )
    }

    #[test]
    fn trimming_the_left_edge_moves_the_offset() {
        let d = Drag {
            kind: DragKind::ResizeLeft,
            original: vec![audio(16, 32)],
            index: 0,
            others: vec![],
            origin: pos2(HEADER_W + 16.0 * 8.0, RULER_H + TRACK_H * 1.5),
        };
        let out = drag_result(
            &d,
            pos2(HEADER_W + 24.0 * 8.0, RULER_H),
            8.0,
            4 * TICKS_PER_STEP,
        );
        assert_eq!((out[0].start, out[0].length, out[0].offset), (24, 24, 8));
        // Never before the start of the file.
        let out = drag_result(&d, pos2(HEADER_W, RULER_H), 8.0, 4 * TICKS_PER_STEP);
        assert_eq!((out[0].start, out[0].offset), (16, 0));
    }

    #[test]
    fn fade_handles_drag_in_ticks_within_the_clip() {
        let d = Drag {
            kind: DragKind::FadeIn,
            original: vec![audio(0, 16)],
            index: 0,
            others: vec![],
            origin: pos2(HEADER_W + 4.0, RULER_H + TRACK_H + 6.0),
        };
        // 8 points per step = 3 ticks per point: 16 points = 48 ticks.
        let out = drag_result(&d, pos2(HEADER_W + 20.0, RULER_H), 8.0, 16 * TICKS_PER_STEP);
        assert_eq!(out[0].fade_in, 48);
        let out = drag_result(
            &d,
            pos2(HEADER_W + 9999.0, RULER_H),
            8.0,
            16 * TICKS_PER_STEP,
        );
        assert_eq!(
            out[0].fade_in,
            16 * TICKS_PER_STEP,
            "at most the clip length"
        );
        let d = Drag {
            kind: DragKind::FadeOut,
            ..d
        };
        let out = drag_result(&d, pos2(HEADER_W - 12.0, RULER_H), 8.0, 16 * TICKS_PER_STEP);
        assert_eq!(out[0].fade_out, 48, "dragging left lengthens the fade-out");
    }

    #[test]
    fn cuts_land_on_the_finest_visible_lines_not_on_bars() {
        assert_eq!(cut_grid(1.5), 4 * TICKS_PER_STEP, "zoomed out: beats");
        assert_eq!(cut_grid(8.0), TICKS_PER_STEP, "default zoom: steps");
        assert_eq!(cut_grid(12.0), TICKS_PER_STEP / 2);
        assert_eq!(cut_grid(48.0), TICKS_PER_STEP / 4);
        let step = u64::from(TICKS_PER_STEP);
        let c = audio(0, 32);
        assert_eq!(cut_tick(&c, 5 * step + 3, TICKS_PER_STEP), Some(5 * step));
        assert_eq!(cut_tick(&c, 5 * step + 3, 1), Some(5 * step + 3), "free");
        assert_eq!(cut_tick(&c, 0, TICKS_PER_STEP), Some(step), "never empty");
        assert_eq!(cut_tick(&audio(3, 1), 3 * step, TICKS_PER_STEP), None);
        // Patterns stay on the step grid even when cut freely.
        assert_eq!(cut_tick(&clip(0, 16), 5 * step + 3, 1), Some(5 * step));
    }

    #[test]
    fn slicing_with_the_default_snap_cuts_on_steps_across_tracks() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        let mut voice = audio(0, 32);
        voice.track = 2;
        shell.edit(Command::SetClips(vec![audio(0, 32), voice]));
        assert_eq!(shell.playlist.snap, Snap::Bar);
        let slice = |shell: &mut Shell, x: f32, alt: bool| {
            let clips = shell.project.playlist.clips.clone();
            let (w, grid) = (shell.playlist.step_w, shell.slice_grid(alt));
            let cuts = cuts_at(&clips, &vec![true; clips.len()], w, x, (1, 2), grid);
            shell.slice_clips(&cuts);
        };
        slice(&mut shell, HEADER_W + 5.0 * 8.0 + 1.0, false);
        let starts = |s: &Shell| -> Vec<(u16, u64)> {
            let clips = &s.project.playlist.clips;
            clips.iter().map(|c| (c.track, c.start_tick())).collect()
        };
        assert_eq!(starts(&shell), [(1, 0), (1, 120), (2, 0), (2, 120)]);
        assert_eq!(shell.playlist.selected.len(), 2, "the right parts");
        // Alt: half a step further, in the middle of step 10.
        slice(&mut shell, HEADER_W + 10.5 * 8.0, true);
        assert_eq!(shell.project.playlist.clips.len(), 6);
        let last = &shell.project.playlist.clips[2];
        assert_eq!((last.start_tick(), last.offset_ticks()), (252, 252));
        assert_eq!(last.end_tick(), 32 * 24);
        assert!(shell.history.undo(&mut shell.project));
        assert_eq!(shell.project.playlist.clips.len(), 4, "one undo step");
    }

    #[test]
    fn slicing_and_track_switches_through_the_shell() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        let clip = audio(0, 32);
        shell.edit(Command::SetClips(vec![clip.clone()]));
        shell.playlist.selected = vec![clip];
        shell.playlist.marker = 8.0;
        shell.slice_selected_at_marker();
        let clips = &shell.project.playlist.clips;
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[1].start, clips[1].offset), (8, 8));
        shell.duplicate_selected();
        assert_eq!(shell.project.playlist.clips.len(), 3);
        shell.change_selected(false, &|c| c.gain = -60);
        assert!(
            shell
                .project
                .playlist
                .clips
                .iter()
                .any(|c| c.gain == -60 && c.start == 32)
        );
        assert_eq!(
            shell.playlist.selected[0].gain, -60,
            "selection follows the edit"
        );
        shell.delete_selected();
        assert_eq!(shell.project.playlist.clips.len(), 2);
    }

    /// One second of silence for any `.wav` path.
    struct OneSecond;

    impl crate::SampleBackend for OneSecond {
        fn load(&self, _: &std::path::Path) -> Result<crate::SampleData, String> {
            Ok(crate::SampleData {
                left: vec![0.0; 48_000],
                right: vec![0.0; 48_000],
                sample_rate: 48_000,
            })
        }

        fn is_audio_file(&self, path: &std::path::Path) -> bool {
            path.extension().is_some_and(|e| e == "wav")
        }
    }

    #[test]
    fn ruler_labels_thin_out_when_zoomed_out() {
        assert_eq!(label_stride(128.0), 1);
        assert_eq!(label_stride(30.0), 2);
        assert_eq!(label_stride(16.0), 4);
    }

    #[test]
    fn times_read_as_minutes_seconds_hundredths() {
        assert_eq!(crate::shell::format_time(0.0), "0:00.00");
        assert_eq!(crate::shell::format_time(75.5), "1:15.50");
    }

    #[test]
    fn playback_starts_between_steps_where_the_marker_is() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.song_mode = true;
        shell.set_marker(10.25);
        shell.toggle_play(0.0);
        assert_eq!(shell.playlist.play_from, 10);
        assert!((shell.transport.steps_at - 0.25).abs() < 1e-9);
        let beat = shell.beat_position(0.0);
        assert_eq!(shell.song_step(beat), Some(10.25));
    }

    #[test]
    fn sample_folders_are_remembered() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.add_sample_folder(std::path::PathBuf::from("/music/loops"));
        let text = shell.take_settings_change().expect("settings changed");
        let mut other = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        other.load_settings(&ctx, Some(&text));
        assert_eq!(other.browser_settings(), shell.browser_settings());
        assert!(text.contains("sample_folder = /music/loops"));
    }

    #[test]
    fn dropped_audio_files_become_clips_as_long_as_the_file() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.set_sample_backend(Box::new(OneSecond), None);
        let files = [
            std::path::PathBuf::from("/x/a.wav"),
            std::path::PathBuf::from("/x/notes.txt"),
            std::path::PathBuf::from("/x/b.wav"),
        ];
        shell.drop_audio_files(&files, Some((2, 16)));
        let clips = &shell.project.playlist.clips;
        assert_eq!(clips.len(), 2, "the text file is skipped");
        // 120 BPM: 8 steps per second.
        assert!(clips.iter().all(|c| c.start == 16 && c.length == 8));
        let mut tracks: Vec<u16> = clips.iter().map(|c| c.track).collect();
        tracks.sort_unstable();
        assert_eq!(
            tracks,
            vec![2, 3],
            "second file goes to the next free track"
        );
        assert!(shell.song_mode);
        assert!(shell.history.undo(&mut shell.project));
        assert!(shell.project.playlist.clips.is_empty(), "one undo step");
    }
}
