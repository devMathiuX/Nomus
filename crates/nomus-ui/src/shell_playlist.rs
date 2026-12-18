//! The Playlist: pattern and audio clips on tracks, a loop region, and the
//! pattern/song transport mode.
//!
//! Clip gestures preview by applying [`Command::SetClips`] directly and commit one history
//! entry on release, like the Piano Roll.

use egui::{Align2, CornerRadius, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui};
use egui::{pos2, vec2};
use nomus_core::{Clip, ClipSource, Command, PLAYLIST_TRACKS};
use nomus_engine::RenderPlan;

use super::Shell;
use super::view::{ViewNav, ZoomRange};

/// Track row height.
const TRACK_H: f32 = 46.0;
/// Track header width.
const HEADER_W: f32 = 64.0;
/// Ruler height.
const RULER_H: f32 = 34.0;
/// Resize grab zone at a clip's right edge.
const EDGE: f32 = 6.0;
/// Empty bars shown after the song end, for room to drop clips.
const SPARE_BARS: u32 = 16;
/// Mouse and keyboard controls of the Playlist, as in FL Studio.
const MOUSE_HELP: &str = "Left click: place the selected pattern · drag a clip to move it, its right edge to resize\n\
Right click: delete a clip · right-drag: delete every clip you pass over\n\
Ctrl + mouse wheel: zoom at the cursor · Page Up / Page Down: zoom\n\
Middle button drag: move the view · wheel: scroll tracks · Shift + wheel: scroll time\n\
Ruler: click or drag to set where playback and recording start · Ctrl + drag: loop region\n\
Alt: ignore the snap while placing or moving\n\
Home: back to the start · Shift+0: centre on the song position · Shift+4: show the whole song\n\
Drag audio files from the browser or your file manager onto a track";
/// Horizontal zoom limits, in points per step.
const ZOOM: ZoomRange = ZoomRange {
    min: 1.5,
    max: 48.0,
    origin: HEADER_W,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Move,
    Resize,
    Loop,
    /// The song position marker, dragged along the ruler.
    Marker,
}

#[derive(Debug, Clone)]
struct Drag {
    kind: DragKind,
    original: Vec<Clip>,
    index: usize,
    origin: Pos2,
}

#[derive(Debug)]
pub(super) struct PlaylistState {
    /// Width of one step in points (zoom).
    step_w: f32,
    /// Snap in steps (a bar by default; 0 = use the bar length).
    snap_beats: bool,
    drag: Option<Drag>,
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
    /// Clips as they were when a right-button erase drag began.
    erase: Option<Vec<Clip>>,
}

impl Default for PlaylistState {
    fn default() -> Self {
        Self {
            step_w: 8.0,
            snap_beats: false,
            nav: ViewNav::default(),
            erase: None,
            drag: None,
            marker: 0.0,
            play_from: 0,
            record_track: None,
            count_in: true,
        }
    }
}

fn hit(clips: &[Clip], visible: &[bool], step_w: f32, p: Pos2) -> Option<(usize, bool)> {
    clips.iter().enumerate().rev().find_map(|(i, c)| {
        if !visible[i] {
            return None;
        }
        let r = clip_rect(c, step_w);
        r.contains(p).then(|| (i, p.x >= r.right() - EDGE))
    })
}

fn clip_rect(c: &Clip, step_w: f32) -> Rect {
    Rect::from_min_max(
        pos2(
            HEADER_W + c.start as f32 * step_w,
            RULER_H + f32::from(c.track) * TRACK_H + 2.0,
        ),
        pos2(
            HEADER_W + c.end() as f32 * step_w,
            RULER_H + f32::from(c.track + 1) * TRACK_H - 2.0,
        ),
    )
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
        let bar = u32::from(self.project.time_signature.numerator.max(1)) * 4;
        let to = if recording {
            from.saturating_add(nomus_engine::MAX_SONG_STEPS)
        } else {
            self.project.song_length().max(from + bar)
        };
        (from, to)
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
                            p.bg_base
                        } else {
                            p.text_muted
                        });
                        let b = egui::Button::new(text)
                            .fill(if on { p.accent_pulse } else { p.bg_raised })
                            .min_size(vec2(40.0, 20.0));
                        if ui
                            .add(b)
                            .on_hover_text("Play the pattern or the Playlist (L)")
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
                    "Only audio files (wav, mp3, flac, ogg, aiff) can be dropped here",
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
        if self.playlist.snap_beats {
            4
        } else {
            u32::from(self.project.time_signature.numerator.max(1)) * 4
        }
    }

    /// FL Studio's right button: a click deletes the clip under the cursor and a drag
    /// deletes every clip it passes over, as one undo step.
    fn erase_clips(&mut self, ui: &Ui, pointer: Option<Pos2>, viewport: Rect, visible: &[bool]) {
        let (pressed, down) = ui.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Secondary),
                i.pointer.secondary_down(),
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

    /// The Playlist tab.
    pub(super) fn playlist(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        let clips = self.project.playlist.clips.clone();
        let visible: Vec<bool> = clips
            .iter()
            .map(|c| match &c.source {
                ClipSource::Pattern(id) => self.project.pattern(*id).is_some(),
                ClipSource::Audio { .. } | ClipSource::Automation { .. } => true,
            })
            .collect();
        let bar = u32::from(self.project.time_signature.numerator.max(1)) * 4;
        let song_len = self.project.song_length();
        ui.horizontal(|ui| {
            let name = self
                .project
                .pattern(self.pattern)
                .map(|x| x.name.clone())
                .unwrap_or_default();
            ui.label(RichText::new(format!("Click to place: {name}")).color(p.text_muted));
            ui.add_space(12.0);
            ui.label(RichText::new("SNAP").size(11.0).color(p.text_muted));
            ui.selectable_value(&mut self.playlist.snap_beats, false, "Bar");
            ui.selectable_value(&mut self.playlist.snap_beats, true, "Beat");
            ui.add_space(12.0);
            ui.label(RichText::new("ZOOM").size(11.0).color(p.text_muted));
            ui.add(
                egui::Slider::new(&mut self.playlist.step_w, ZOOM.min..=ZOOM.max)
                    .logarithmic(true)
                    .show_value(false),
            )
            .on_hover_text("Ctrl + mouse wheel zooms at the cursor. PgUp/PgDn also zoom.");
            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("{} bars", song_len / bar))
                    .color(p.text_muted)
                    .monospace(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("Ctrl+wheel zoom · middle-drag pans · right-drag erases")
                        .color(p.text_muted)
                        .size(11.0),
                )
                .truncate(),
            )
            .on_hover_text(MOUSE_HELP);
        });
        ui.add_space(4.0);
        self.record_bar(ui, beat);
        ui.add_space(6.0);
        let jump = self.playlist_navigation(ui, beat, song_len.max(bar));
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
        let (resp, painter) = ui.allocate_painter(content, Sense::click_and_drag());
        let o = resp.rect.min.to_vec2();
        let bar = u32::from(self.project.time_signature.numerator.max(1)) * 4;
        // Holding Alt bypasses the snap, as in FL Studio.
        let snap = if ui.input(|i| i.modifiers.alt) {
            1
        } else {
            self.snap_steps()
        };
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

        // Tracks and grid.
        for t in 0..PLAYLIST_TRACKS {
            let y = RULER_H + f32::from(t) * TRACK_H;
            let fill = if t % 2 == 0 {
                p.bg_surface
            } else {
                p.bg_base.gamma_multiply(0.6)
            };
            painter.rect_filled(
                Rect::from_min_max(pos2(HEADER_W, y), pos2(content.x, y + TRACK_H)).translate(o),
                CornerRadius::ZERO,
                fill,
            );
        }
        let first_bar = step_at(viewport.min.x) / bar;
        let last_bar = step_at(viewport.max.x) / bar + 1;
        for b in first_bar..=last_bar {
            let x = HEADER_W + (b * bar) as f32 * step_w;
            painter.line_segment(
                [pos2(x, RULER_H) + o, pos2(x, content.y) + o],
                Stroke::new(1.0, p.line_subtle),
            );
        }
        // Ruler band (sticky) with the loop region.
        let ruler = Rect::from_min_max(
            pos2(viewport.min.x, viewport.min.y),
            pos2(viewport.max.x, viewport.min.y + RULER_H),
        );
        painter.rect_filled(
            ruler.translate(o),
            CornerRadius::ZERO,
            p.bg_raised.gamma_multiply(0.7),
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
                p.accent_ion.gamma_multiply(0.35),
            );
            painter.rect_stroke(
                r.translate(o),
                CornerRadius::same(3),
                Stroke::new(1.0, p.accent_ion),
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
                pos2(x + 8.0, viewport.min.y + 9.0) + o,
                Align2::LEFT_CENTER,
                format!("{}", b + 1),
                FontId::monospace(11.0),
                p.text_primary,
            );
            // The time under each bar number, so positions read in seconds too.
            painter.text(
                pos2(x + 8.0, viewport.min.y + 24.0) + o,
                Align2::LEFT_CENTER,
                super::format_time(self.steps_to_seconds(f64::from(b * bar)))
                    .trim_end_matches(".00")
                    .to_owned(),
                FontId::monospace(9.0),
                p.text_muted,
            );
            // Beat ticks, while there is room for them.
            if label_every > 1 || bar as f32 * step_w < 24.0 {
                continue;
            }
            for k in 1..bar / 4 {
                let tx = x + (k * 4) as f32 * step_w;
                painter.line_segment(
                    [
                        pos2(tx, viewport.min.y + RULER_H - 5.0) + o,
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
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(press) = ui.input(|i| i.pointer.press_origin()).map(|q| q - o)
        {
            if in_ruler(press) {
                // FL Studio style: drag the ruler to move the song position, Ctrl-drag to
                // select a loop region.
                let loop_select = ui.input(|i| i.modifiers.command);
                self.playlist.drag = Some(Drag {
                    kind: if loop_select {
                        DragKind::Loop
                    } else {
                        DragKind::Marker
                    },
                    original: clips.to_vec(),
                    index: 0,
                    origin: press,
                });
            } else if let Some((i, edge)) = hit(clips, visible, step_w, press) {
                self.playlist.drag = Some(Drag {
                    kind: if edge {
                        DragKind::Resize
                    } else {
                        DragKind::Move
                    },
                    original: clips.to_vec(),
                    index: i,
                    origin: press,
                });
            }
        }
        let step_at_f = |x: f32| f64::from(((x - HEADER_W) / step_w).max(0.0));
        if let (Some(d), Some(q)) = (&self.playlist.drag, pointer)
            && d.kind == DragKind::Marker
        {
            // Follows the pointer smoothly; playback jumps there on release.
            self.playlist.marker = step_at_f(q.x);
        }
        if let (Some(d), Some(q)) = (self.playlist.drag.clone(), pointer)
            && !matches!(d.kind, DragKind::Loop | DragKind::Marker)
        {
            let moved = drag_result(&d, q, step_w, snap);
            if moved != clips {
                self.preview_clips(moved);
            }
        }
        if resp.drag_stopped()
            && let Some(d) = self.playlist.drag.take()
        {
            if d.kind == DragKind::Marker {
                let at = self.playlist.marker;
                self.set_marker(at);
            } else if d.kind == DragKind::Loop {
                if let Some((a, b)) = region
                    && a < b
                {
                    self.edit(Command::SetLoopRegion(Some((a, b))));
                }
            } else {
                let moved = clips.to_vec();
                self.preview_clips(d.original.clone());
                if moved != d.original {
                    self.edit(Command::SetClips(moved));
                }
            }
        }
        if resp.clicked()
            && let Some(q) = pointer
            && in_ruler(q)
            && !in_header(q)
        {
            // No snapping: the marker goes exactly where you click.
            self.set_marker(step_at_f(q.x));
        }
        if resp.clicked()
            && let Some(q) = pointer
            && in_header(q)
            && !in_ruler(q)
        {
            let t = track_at(q);
            self.playlist.record_track = (self.playlist.record_track != Some(t)).then_some(t);
        }
        if resp.clicked()
            && let Some(q) = pointer
            && !in_ruler(q)
            && !in_header(q)
            && hit(clips, visible, step_w, q).is_none()
            && self.project.pattern(self.pattern).is_some()
        {
            let track = ((q.y - RULER_H) / TRACK_H)
                .floor()
                .clamp(0.0, f32::from(PLAYLIST_TRACKS - 1)) as u16;
            let length = self
                .project
                .pattern(self.pattern)
                .map_or(bar, |x| u32::from(x.length));
            let mut out = clips.to_vec();
            out.push(Clip {
                track,
                start: floor_snapped(q.x),
                length,
                source: ClipSource::Pattern(self.pattern),
            });
            self.edit(Command::SetClips(out));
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
        self.erase_clips(ui, pointer_in, viewport, visible);

        // Clips.
        let painter = painter.with_clip_rect(
            Rect::from_min_max(
                pos2(viewport.min.x + HEADER_W, viewport.min.y + RULER_H),
                viewport.max,
            )
            .translate(o),
        );
        for (i, c) in clips.iter().enumerate() {
            if !visible[i] {
                continue;
            }
            let r = clip_rect(c, step_w);
            if !r.intersects(viewport) {
                continue;
            }
            let (color, label) = match &c.source {
                ClipSource::Pattern(id) => {
                    let pat = self.project.pattern(*id);
                    let col = pat.map_or(p.accent_pulse, |x| {
                        egui::Color32::from_rgb(x.color.0, x.color.1, x.color.2)
                    });
                    (col, pat.map(|x| x.name.clone()).unwrap_or_default())
                }
                ClipSource::Audio { path } => (
                    p.accent_ion,
                    std::path::Path::new(path)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ),
                ClipSource::Automation { target, .. } => {
                    (p.text_muted, self.automation_name(*target))
                }
            };
            painter.rect_filled(
                r.translate(o),
                CornerRadius::same(4),
                color.gamma_multiply(0.35),
            );
            painter.rect_stroke(
                r.translate(o),
                CornerRadius::same(4),
                Stroke::new(1.0, color),
                egui::StrokeKind::Inside,
            );
            if let ClipSource::Automation { points, .. } = &c.source {
                super::automation::paint_curve(
                    &painter,
                    r.translate(o).shrink2(vec2(1.0, 6.0)),
                    c.length * nomus_core::TICKS_PER_STEP,
                    points,
                    p.accent_pulse,
                );
            }
            // Pattern repeats.
            if let ClipSource::Pattern(id) = &c.source
                && let Some(pat) = self.project.pattern(*id)
            {
                let plen = u32::from(pat.length.max(1));
                let mut s = c.start + plen;
                while s < c.end() {
                    let x = HEADER_W + s as f32 * step_w;
                    painter.line_segment(
                        [pos2(x, r.top() + 4.0) + o, pos2(x, r.bottom() - 4.0) + o],
                        Stroke::new(1.0, color.gamma_multiply(0.6)),
                    );
                    s += plen;
                }
            }
            if let ClipSource::Audio { path } = &c.source {
                let resolved = self.resolve_sample_path(path);
                if let Some(peaks) = self.peaks(&resolved) {
                    let area = Rect::from_min_max(
                        pos2(r.left() + 1.0, r.top() + 15.0),
                        pos2(r.right() - 1.0, r.bottom() - 2.0),
                    );
                    paint_waveform(
                        &painter,
                        area.translate(o),
                        viewport.translate(o).x_range(),
                        &peaks,
                        15.0 / self.project.bpm.max(1.0) / step_w,
                        color,
                    );
                }
            }
            // The name stays inside its clip.
            let inside = painter.with_clip_rect(
                r.translate(o)
                    .shrink2(vec2(3.0, 0.0))
                    .intersect(painter.clip_rect()),
            );
            // The name stays in view when the clip starts left of the screen.
            let name_x = r.left().max(viewport.min.x + HEADER_W);
            inside.text(
                pos2(name_x + 5.0, r.top() + 2.0) + o,
                Align2::LEFT_TOP,
                label,
                FontId::proportional(11.0),
                p.text_primary,
            );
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
        // Song position marker (where playback and recording start).
        let mx = HEADER_W + self.playlist.marker as f32 * step_w;
        let marker_drag = matches!(&self.playlist.drag, Some(d) if d.kind == DragKind::Marker);
        let ruler_hover = resp
            .hover_pos()
            .is_some_and(|q| (q - o).y < viewport.min.y + RULER_H);
        if !(self.transport.playing && self.song_mode) {
            painter.line_segment(
                [pos2(mx, viewport.min.y) + o, pos2(mx, viewport.max.y) + o],
                Stroke::new(1.5, p.accent_pulse.gamma_multiply(0.8)),
            );
        }
        if let Some(x) = playhead {
            painter.line_segment(
                [pos2(x, viewport.min.y) + o, pos2(x, viewport.max.y) + o],
                Stroke::new(1.5, p.accent_pulse),
            );
        }
        let top = viewport.min.y;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                pos2(mx - 6.0, top + RULER_H - 12.0) + o,
                pos2(mx + 6.0, top + RULER_H - 12.0) + o,
                pos2(mx, top + RULER_H) + o,
            ],
            p.accent_pulse,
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
                p.bg_base,
            );
            let pos = pos2(x + 8.0, top + RULER_H + 4.0) + o;
            ui.painter().rect_filled(
                Rect::from_min_size(pos, galley.size()).expand2(vec2(5.0, 2.0)),
                CornerRadius::same(4),
                p.accent_pulse,
            );
            ui.painter().galley(pos, galley, p.bg_base);
            if !marker_drag {
                ui.painter().line_segment(
                    [pos2(x, top) + o, pos2(x, top + RULER_H) + o],
                    Stroke::new(1.0, p.accent_pulse.gamma_multiply(0.6)),
                );
            }
        }
        if self.transport.playing && self.song_mode && beat < 0.0 {
            let left = (-beat).ceil() as u32;
            let galley = ui.painter().layout_no_wrap(
                format!("Count-in  {left}"),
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

        // Sticky track headers.
        for t in 0..PLAYLIST_TRACKS {
            let y = RULER_H + f32::from(t) * TRACK_H;
            let r =
                Rect::from_min_size(pos2(viewport.min.x, y), vec2(HEADER_W - 2.0, TRACK_H - 1.0));
            let armed = self.playlist.record_track == Some(t);
            ui.painter().rect_filled(
                r.translate(o),
                CornerRadius::ZERO,
                if armed {
                    p.state_clip.gamma_multiply(0.25)
                } else {
                    p.bg_raised
                },
            );
            ui.painter().text(
                pos2(r.left() + 6.0, r.center().y) + o,
                Align2::LEFT_CENTER,
                format!("Track {}", t + 1),
                FontId::proportional(11.0),
                if armed { p.text_primary } else { p.text_muted },
            );
            if armed {
                ui.painter().circle_filled(
                    pos2(r.right() - 8.0, r.center().y) + o,
                    4.0,
                    p.state_clip,
                );
            }
        }
        if let Some(q) = resp.hover_pos().map(|q| q - o)
            && in_header(q)
            && !in_ruler(q)
        {
            resp.clone()
                .on_hover_text("Click to record onto this track");
        }
        if let Some(q) = resp.hover_pos().map(|q| q - o)
            && let Some((_, true)) = hit(clips, visible, step_w, q)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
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

fn paint_waveform(
    painter: &egui::Painter,
    area: Rect,
    visible: egui::Rangef,
    peaks: &[f32],
    seconds_per_point: f32,
    color: egui::Color32,
) {
    let bins = super::browser::PEAK_BINS_PER_SECOND;
    let mid = area.center().y;
    let half = area.height() / 2.0;
    let from = area.left().max(visible.min).floor();
    let to = area.right().min(visible.max);
    let mut x = from;
    while x < to {
        let t = (x - area.left()) * seconds_per_point;
        let a = (t * bins) as usize;
        if a >= peaks.len() {
            break;
        }
        let b = (((t + seconds_per_point) * bins) as usize).clamp(a + 1, peaks.len());
        let peak = peaks[a..b].iter().fold(0.0f32, |m, v| m.max(*v));
        let h = (peak * half).max(0.5);
        painter.line_segment(
            [pos2(x, mid - h), pos2(x, mid + h)],
            Stroke::new(1.0, color.gamma_multiply(0.9)),
        );
        x += 1.0;
    }
}

/// The clip list a move or resize produces when the pointer is at `q`.
fn drag_result(d: &Drag, q: Pos2, step_w: f32, snap: u32) -> Vec<Clip> {
    let mut out = d.original.clone();
    let Some(c) = out.get_mut(d.index) else {
        return out;
    };
    let delta = ((q.x - d.origin.x) / step_w).round() as i64;
    let snap = i64::from(snap.max(1));
    let round = |v: i64| ((v + snap / 2).div_euclid(snap)) * snap;
    match d.kind {
        DragKind::Move => {
            c.start = round(i64::from(c.start) + delta).max(0) as u32;
            let dt = ((q.y - d.origin.y) / TRACK_H).round() as i64;
            c.track = (i64::from(c.track) + dt).clamp(0, i64::from(PLAYLIST_TRACKS - 1)) as u16;
        }
        DragKind::Resize => {
            let end = round(i64::from(c.end()) + delta);
            c.length = (end - i64::from(c.start)).max(snap) as u32;
        }
        DragKind::Loop | DragKind::Marker => {}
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
        }
    }

    #[test]
    fn move_snaps_to_bars_and_changes_track() {
        let d = Drag {
            kind: DragKind::Move,
            original: vec![clip(16, 16)],
            index: 0,
            origin: pos2(HEADER_W + 20.0 * 8.0, RULER_H + TRACK_H * 1.5),
        };
        let q = pos2(HEADER_W + 30.0 * 8.0, RULER_H + TRACK_H * 3.5);
        let out = drag_result(&d, q, 8.0, 16);
        assert_eq!((out[0].start, out[0].track), (32, 3));
    }

    #[test]
    fn resize_keeps_one_snap_unit() {
        let d = Drag {
            kind: DragKind::Resize,
            original: vec![clip(0, 32)],
            index: 0,
            origin: pos2(HEADER_W + 32.0 * 8.0, RULER_H + 5.0),
        };
        let out = drag_result(&d, pos2(0.0, RULER_H + 5.0), 8.0, 16);
        assert_eq!(out[0].length, 16);
        let out = drag_result(&d, pos2(HEADER_W + 60.0 * 8.0, RULER_H), 8.0, 16);
        assert_eq!(out[0].length, 64);
    }

    #[test]
    fn hit_respects_visibility_and_edges() {
        let clips = [clip(0, 16)];
        let mid = pos2(HEADER_W + 8.0 * 8.0, RULER_H + TRACK_H * 1.5);
        let edge = pos2(HEADER_W + 16.0 * 8.0 - 2.0, RULER_H + TRACK_H * 1.5);
        assert_eq!(hit(&clips, &[true], 8.0, mid), Some((0, false)));
        assert_eq!(hit(&clips, &[true], 8.0, edge), Some((0, true)));
        assert_eq!(hit(&clips, &[false], 8.0, mid), None);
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
