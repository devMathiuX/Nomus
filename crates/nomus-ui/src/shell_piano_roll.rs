//! The Piano Roll: draw, select, move, resize and delete notes, with snap, a velocity
//! lane and quantize.
//!
//! Gestures follow the knob model: while dragging, the edited note list is applied to the
//! project directly as a preview; on release the original is restored and one
//! [`Command::SetNotes`] goes through history, so a whole drag is a single undo step.

use egui::{
    Align2, CornerRadius, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use nomus_core::{ChannelId, Command, Instrument, MAX_KEY, Note, TICKS_PER_STEP};
use nomus_engine::{EngineCommand, MAX_CHANNELS};

use super::Shell;
use super::view::{ViewNav, ZoomRange};
use crate::i18n::tr;

/// Height of one key row, in points.
const ROW_H: f32 = 14.0;
/// Width of one sixteenth-note step, in points.
const STEP_W: f32 = 28.0;
/// Mouse and keyboard controls of the Piano Roll, as in FL Studio.
const MOUSE_HELP: &str = "Left click: draw a note · drag a note to move it, its right edge to resize\n\
Drag on empty space: box-select · Ctrl+A: select all · Delete: delete selected · Q: quantize\n\
Right click: delete a note · right-drag: delete every note you pass over\n\
Ctrl + mouse wheel: zoom at the cursor · Page Up / Page Down: zoom · Shift+4: show the whole pattern\n\
Middle button drag: move the view · wheel: scroll keys · Shift + wheel: scroll time\n\
Alt: ignore the snap while drawing or moving";
/// Horizontal zoom limits, in points per step.
const ZOOM: ZoomRange = ZoomRange {
    min: 4.0,
    max: 120.0,
    origin: KEYS_W,
};
/// Width of the sticky keyboard column.
const KEYS_W: f32 = 44.0;
/// Height of the velocity lane.
const LANE_H: f32 = 64.0;
/// Grab zone at a note's right edge that resizes instead of moving.
const EDGE: f32 = 6.0;
/// Keys in the editor (MIDI 0..=127).
const KEYS: u8 = MAX_KEY + 1;

/// Grid resolution for drawing, moving and quantizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Snap {
    Off,
    QuarterStep,
    HalfStep,
    Step,
    Beat,
}

impl Snap {
    const ALL: [Self; 5] = [
        Self::Off,
        Self::QuarterStep,
        Self::HalfStep,
        Self::Step,
        Self::Beat,
    ];

    fn ticks(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::QuarterStep => TICKS_PER_STEP / 4,
            Self::HalfStep => TICKS_PER_STEP / 2,
            Self::Step => TICKS_PER_STEP,
            Self::Beat => TICKS_PER_STEP * 4,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::QuarterStep => "1/4 step",
            Self::HalfStep => "1/2 step",
            Self::Step => "Step",
            Self::Beat => "Beat",
        }
    }

    /// Rounds `tick` down to the grid.
    fn floor(self, tick: i64) -> i64 {
        let g = i64::from(self.ticks());
        tick.div_euclid(g) * g
    }

    /// Rounds `tick` to the nearest grid line.
    fn round(self, tick: i64) -> i64 {
        let g = i64::from(self.ticks());
        (tick + g / 2).div_euclid(g) * g
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Move,
    Resize,
    Velocity,
    Select,
}

#[derive(Debug, Clone)]
struct Drag {
    kind: DragKind,
    /// Notes when the drag started (the preview is rebuilt from these every frame).
    original: Vec<Note>,
    /// Indices into `original` being edited.
    targets: Vec<usize>,
    /// Index into `original` of the note under the pointer at press.
    anchor: usize,
    /// Pointer position at press (content coordinates for the grid).
    origin: Pos2,
}

#[derive(Debug)]
pub(super) struct PianoState {
    channel: Option<ChannelId>,
    snap: Snap,
    /// Length given to newly drawn notes (the last one drawn or resized).
    draw_length: u32,
    /// Selected notes by identity (start, key), which survives re-sorting.
    selected: Vec<(u32, u8)>,
    drag: Option<Drag>,
    /// Current selection rectangle in content coordinates.
    select_rect: Option<Rect>,
    scrolled: bool,
    /// Horizontal scroll offset, shared with the velocity lane.
    scroll_x: f32,
    /// Width of one step in points (horizontal zoom).
    step_w: f32,
    /// Zoom and pan state (Ctrl+wheel, middle-drag).
    nav: ViewNav,
    /// Notes as they were when a right-button erase drag began.
    erase: Option<Vec<Note>>,
    /// MIDI target last sent to the engine.
    midi_target: Option<usize>,
    /// Whether a MIDI target was ever sent.
    midi_sent: bool,
}

impl Default for PianoState {
    fn default() -> Self {
        Self {
            channel: None,
            snap: Snap::Step,
            draw_length: TICKS_PER_STEP,
            selected: Vec::new(),
            drag: None,
            select_rect: None,
            scrolled: false,
            scroll_x: 0.0,
            step_w: STEP_W,
            nav: ViewNav::default(),
            erase: None,
            midi_target: None,
            midi_sent: false,
        }
    }
}

fn tick_x(w: f32, tick: i64) -> f32 {
    KEYS_W + tick as f32 * w / TICKS_PER_STEP as f32
}

fn x_tick(w: f32, x: f32) -> i64 {
    ((x - KEYS_W) * TICKS_PER_STEP as f32 / w).floor() as i64
}

fn key_y(key: u8) -> f32 {
    f32::from(MAX_KEY - key) * ROW_H
}

fn y_key(y: f32) -> i32 {
    i32::from(MAX_KEY) - (y / ROW_H).floor() as i32
}

fn is_black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

fn note_rect(w: f32, n: &Note) -> Rect {
    Rect::from_min_max(
        pos2(tick_x(w, i64::from(n.start)), key_y(n.key) + 1.0),
        pos2(
            tick_x(w, i64::from(n.start + n.length)).max(tick_x(w, i64::from(n.start)) + 3.0),
            key_y(n.key) + ROW_H - 1.0,
        ),
    )
}

fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 1
    )
}

/// Topmost note under content position `p`, and whether it is on the resize edge.
fn hit(w: f32, notes: &[Note], p: Pos2) -> Option<(usize, bool)> {
    notes.iter().enumerate().rev().find_map(|(i, n)| {
        let r = note_rect(w, n);
        r.contains(p).then(|| (i, p.x >= r.right() - EDGE))
    })
}

impl Shell {
    /// The selected channel: it receives MIDI input and the Piano Roll edits it. Defaults
    /// to the first synth, else the first channel.
    pub(super) fn selected_channel(&self) -> Option<ChannelId> {
        self.piano_channel()
    }

    /// Selects `channel` for MIDI input and the Piano Roll.
    pub(super) fn select_channel(&mut self, channel: ChannelId) {
        if self.piano.channel != Some(channel) {
            self.piano.channel = Some(channel);
            self.piano.selected.clear();
        }
    }

    /// Points live MIDI input at the selected channel (sent only when it changes).
    pub(super) fn sync_midi_target(&mut self) {
        let target = self
            .selected_channel()
            .and_then(|id| self.project.channels.iter().position(|c| c.id == id))
            .filter(|&i| i < MAX_CHANNELS);
        if !self.piano.midi_sent || self.piano.midi_target != target {
            self.piano.midi_target = target;
            self.piano.midi_sent = true;
            self.send(EngineCommand::SetMidiTarget(target));
        }
    }

    /// The channel the piano roll edits: the chosen one, else the first synth, else the
    /// first channel.
    fn piano_channel(&self) -> Option<ChannelId> {
        let chosen = self
            .piano
            .channel
            .filter(|id| self.project.channel(*id).is_some());
        chosen
            .or_else(|| {
                self.project
                    .channels
                    .iter()
                    .find(|c| matches!(c.instrument, Instrument::Synth(_)))
                    .map(|c| c.id)
            })
            .or_else(|| self.project.channels.first().map(|c| c.id))
    }

    /// Opens the piano roll on `channel`.
    pub(super) fn open_piano_roll(&mut self, channel: ChannelId) {
        self.piano.channel = Some(channel);
        self.piano.selected.clear();
        self.tab = super::Tab::PianoRoll;
    }

    fn audition_key(&mut self, channel: ChannelId, key: u8, velocity: u8) {
        let Some(index) = self.project.channels.iter().position(|c| c.id == channel) else {
            return;
        };
        if index < MAX_CHANNELS {
            self.sync_engine();
            self.send(EngineCommand::Audition {
                channel: index,
                key,
                velocity: f32::from(velocity) / 127.0,
            });
        }
    }

    fn set_notes_preview(&mut self, channel: ChannelId, notes: Vec<Note>) {
        let _ = Command::SetNotes {
            pattern: self.pattern,
            channel,
            notes,
        }
        .apply(&mut self.project);
        self.plan_dirty = true;
    }

    fn commit_notes(&mut self, channel: ChannelId, notes: Vec<Note>) {
        self.edit(Command::SetNotes {
            pattern: self.pattern,
            channel,
            notes,
        });
    }

    /// The Piano Roll tab.
    pub(super) fn piano_roll(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        let Some(channel) = self.piano_channel() else {
            ui.label(
                RichText::new(crate::i18n::tr("Add a channel to write notes.")).color(p.text_muted),
            );
            return;
        };
        let notes: Vec<Note> = self
            .project
            .pattern(self.pattern)
            .map(|pat| pat.notes(channel).to_vec())
            .unwrap_or_default();
        self.piano_toolbar(ui, channel, &notes);
        ui.add_space(6.0);
        self.piano_shortcuts(ui, channel, &notes);

        let length = self.project.pattern(self.pattern).map_or(16, |x| x.length);
        let grid_h = (ui.available_height() - LANE_H - 8.0).max(ROW_H * 8.0);
        let view = Rect::from_min_size(
            ui.available_rect_before_wrap().min,
            vec2(ui.available_width(), grid_h),
        );
        let mut jump = self.piano.nav.input(ui, view, &mut self.piano.step_w, ZOOM);
        let keyboard_free = ui.memory(|m| m.focused().is_none());
        if keyboard_free && ui.input(|i| i.modifiers.shift_only() && i.key_pressed(Key::Num4)) {
            // Shift+4: show the whole pattern.
            self.piano.step_w = ViewNav::fit(view.width(), f32::from(length.max(1)), ZOOM);
            jump = Some(vec2(0.0, self.piano.nav.offset().y));
        }
        let w = self.piano.step_w;
        let content = vec2(
            (tick_x(w, i64::from(u32::from(length) * TICKS_PER_STEP)) + w * 4.0).max(view.width()),
            f32::from(KEYS) * ROW_H,
        );
        let mut area = egui::ScrollArea::both()
            .id_salt("piano_roll")
            .max_height(grid_h)
            .auto_shrink([false, false]);
        if !self.piano.scrolled {
            // Centre around C4–C5 the first time the editor opens.
            area = area.vertical_scroll_offset(key_y(84));
            self.piano.scrolled = true;
        } else if let Some(offset) = jump {
            area = area.scroll_offset(offset);
        }
        let playhead = self.transport.playing.then(|| {
            let steps = (beat * 4.0).rem_euclid(f64::from(length.max(1)));
            steps as f32 * w + KEYS_W
        });
        // Follow the playhead (the Playlist's switch): turn the page when it leaves the view.
        if self.follow
            && jump.is_none()
            && beat >= 0.0
            && let Some(x) = playhead
        {
            let offset = self.piano.nav.offset();
            let x = x - KEYS_W;
            let view_w = view.width() - KEYS_W;
            if x < offset.x || x > offset.x + view_w - 16.0 {
                area = area.scroll_offset(vec2((x - view_w * 0.1).max(0.0), offset.y));
            }
        }
        let out = area.show_viewport(ui, |ui, viewport| {
            self.piano_grid(ui, viewport, content, channel, &notes, playhead);
        });
        self.piano.nav.remember(out.state.clamped_offset());
        ui.add_space(4.0);
        self.velocity_lane(ui, channel, &notes);
    }

    fn piano_toolbar(&mut self, ui: &mut Ui, channel: ChannelId, notes: &[Note]) {
        let p = self.palette;
        ui.horizontal(|ui| {
            let name = self
                .project
                .channel(channel)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let mut chosen = channel;
            egui::ComboBox::from_id_salt("piano_channel")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for c in &self.project.channels {
                        ui.selectable_value(&mut chosen, c.id, &c.name);
                    }
                });
            if chosen != channel {
                self.piano.channel = Some(chosen);
                self.piano.selected.clear();
            }
            ui.add_space(8.0);
            ui.label(RichText::new(tr("Snap")).size(11.0).color(p.text_muted));
            egui::ComboBox::from_id_salt("piano_snap")
                .width(80.0)
                .selected_text(tr(self.piano.snap.label()))
                .show_ui(ui, |ui| {
                    for s in Snap::ALL {
                        ui.selectable_value(&mut self.piano.snap, s, tr(s.label()));
                    }
                });
            let tip = if self.piano.selected.is_empty() {
                tr("Snap the starts of all notes to the grid (Q)")
            } else {
                tr("Snap the starts of the selected notes to the grid (Q)")
            };
            if ui.button(tr("Quantize")).on_hover_text(tip).clicked() {
                self.quantize(channel, notes);
            }
            super::widgets::divider(ui, &p, 22.0);
            if super::widgets::glyph_button(
                ui,
                &p,
                super::widgets::Glyph::Follow,
                self.follow,
                26.0,
            )
            .on_hover_text(tr("Follow the playhead: the view scrolls with playback"))
            .clicked()
            {
                self.follow = !self.follow;
                self.keys.settings_changed = true;
            }
            ui.spacing_mut().slider_width = 90.0;
            ui.add(
                egui::Slider::new(&mut self.piano.step_w, ZOOM.min..=ZOOM.max)
                    .logarithmic(true)
                    .show_value(false),
            )
            .on_hover_text(tr("Zoom (Ctrl + mouse wheel)"));
            super::widgets::glyph_button(ui, &p, super::widgets::Glyph::Help, false, 22.0)
                .on_hover_text(MOUSE_HELP);
        });
    }

    fn piano_shortcuts(&mut self, ui: &mut Ui, channel: ChannelId, notes: &[Note]) {
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        let (delete, all, quantize) = ui.input_mut(|i| {
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    Key::A,
                )),
                i.key_pressed(Key::Q),
            )
        });
        if delete && !self.piano.selected.is_empty() {
            let kept: Vec<Note> = notes
                .iter()
                .filter(|n| !self.piano.selected.contains(&(n.start, n.key)))
                .copied()
                .collect();
            self.piano.selected.clear();
            self.commit_notes(channel, kept);
        }
        if all {
            self.piano.selected = notes.iter().map(|n| (n.start, n.key)).collect();
        }
        if quantize {
            self.quantize(channel, notes);
        }
    }

    /// FL Studio's right button: a click deletes the note under the cursor and a drag
    /// deletes every note it passes over, as one undo step.
    fn erase_notes(&mut self, ui: &Ui, channel: ChannelId, pointer: Option<Pos2>) {
        let (pressed, down) = ui.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Secondary),
                i.pointer.secondary_down(),
            )
        });
        let current = || {
            self.project
                .pattern(self.pattern)
                .map(|pat| pat.notes(channel).to_vec())
                .unwrap_or_default()
        };
        if pressed && pointer.is_some() {
            self.piano.erase = Some(current());
        }
        if self.piano.erase.is_none() {
            return;
        }
        if down {
            let notes = current();
            if let Some(q) = pointer
                && let Some((i, _)) = hit(self.piano.step_w, &notes, q)
            {
                let mut out = notes;
                let n = out.remove(i);
                self.piano.selected.retain(|s| *s != (n.start, n.key));
                self.set_notes_preview(channel, out);
            }
        } else if let Some(original) = self.piano.erase.take() {
            let erased = current();
            if erased != original {
                self.set_notes_preview(channel, original);
                self.commit_notes(channel, erased);
            }
        }
    }

    fn quantize(&mut self, channel: ChannelId, notes: &[Note]) {
        let snap = self.piano.snap;
        let all = self.piano.selected.is_empty();
        let mut out = notes.to_vec();
        let mut selected = Vec::new();
        for n in &mut out {
            if all || self.piano.selected.contains(&(n.start, n.key)) {
                n.start = snap.round(i64::from(n.start)).max(0) as u32;
                if !all {
                    selected.push((n.start, n.key));
                }
            }
        }
        if out != notes {
            self.piano.selected = selected;
            self.commit_notes(channel, out);
        }
    }

    #[allow(clippy::too_many_lines)] // one painter pass: grid, notes, keyboard, playhead
    fn piano_grid(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        content: egui::Vec2,
        channel: ChannelId,
        notes: &[Note],
        playhead: Option<f32>,
    ) {
        let p = self.palette;
        let w = self.piano.step_w;
        let (resp, painter) = ui.allocate_painter(content, Sense::click_and_drag());
        let origin = resp.rect.min.to_vec2();
        self.piano.scroll_x = viewport.min.x;
        let to_screen = |r: Rect| r.translate(origin);
        let length_ticks = self
            .project
            .pattern(self.pattern)
            .map_or(16, |x| u32::from(x.length))
            * TICKS_PER_STEP;
        let end_x = tick_x(w, i64::from(length_ticks));

        // Rows (only the visible ones).
        let first = y_key(viewport.max.y).clamp(0, i32::from(MAX_KEY)) as u8;
        let last = y_key(viewport.min.y).clamp(0, i32::from(MAX_KEY)) as u8;
        for key in first..=last {
            let y = key_y(key);
            let row = Rect::from_min_max(pos2(KEYS_W, y), pos2(content.x, y + ROW_H));
            let fill = if is_black(key) {
                p.bg_base
            } else {
                p.bg_surface
            };
            painter.rect_filled(to_screen(row), CornerRadius::ZERO, fill);
            if key % 12 == 0 {
                painter.line_segment(
                    [
                        pos2(KEYS_W, y + ROW_H) + origin,
                        pos2(content.x, y + ROW_H) + origin,
                    ],
                    Stroke::new(1.0, p.line_subtle),
                );
            }
        }
        // Vertical lines: steps, beats (stronger) and bars.
        let first_step = (x_tick(w, viewport.min.x).max(0) / i64::from(TICKS_PER_STEP)) as u32;
        let last_step = (x_tick(w, viewport.max.x).max(0) / i64::from(TICKS_PER_STEP)) as u32 + 1;
        let bar = self.project.time_signature.steps_per_bar();
        let beat = self.project.time_signature.steps_per_beat();
        for step in first_step..=last_step {
            let x = tick_x(w, i64::from(step * TICKS_PER_STEP));
            let (w, c) = if step.is_multiple_of(bar) {
                (1.5, p.text_muted.gamma_multiply(0.5))
            } else if (step % bar).is_multiple_of(beat) {
                (1.0, p.line_subtle)
            } else {
                (1.0, p.line_subtle.gamma_multiply(0.45))
            };
            painter.line_segment(
                [
                    pos2(x, viewport.min.y) + origin,
                    pos2(x, viewport.max.y) + origin,
                ],
                Stroke::new(w, c),
            );
        }
        // Past the pattern end: dimmed.
        painter.rect_filled(
            to_screen(Rect::from_min_max(
                pos2(end_x, viewport.min.y),
                pos2(content.x, viewport.max.y),
            )),
            CornerRadius::ZERO,
            p.bg_base.gamma_multiply(0.6),
        );

        // Interaction (content coordinates).
        let pointer = resp.interact_pointer_pos().map(|s| s - origin);
        let hover = resp.hover_pos().map(|s| s - origin);
        let over_keys = |q: Pos2| q.x < viewport.min.x + KEYS_W;
        // Holding Alt bypasses the snap, as in FL Studio.
        let snap = if ui.input(|i| i.modifiers.alt) {
            Snap::Off
        } else {
            self.piano.snap
        };
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(q) = resp.interact_pointer_pos().map(|s| s - origin)
            && !over_keys(q)
        {
            let press = ui
                .input(|i| i.pointer.press_origin())
                .map_or(q, |s| s - origin);
            let (kind, targets, anchor) = match hit(w, notes, press) {
                Some((i, edge)) => {
                    let id = (notes[i].start, notes[i].key);
                    if !self.piano.selected.contains(&id) {
                        self.piano.selected = vec![id];
                    }
                    let targets = (0..notes.len())
                        .filter(|j| {
                            self.piano
                                .selected
                                .contains(&(notes[*j].start, notes[*j].key))
                        })
                        .collect();
                    let kind = if edge {
                        DragKind::Resize
                    } else {
                        DragKind::Move
                    };
                    (kind, targets, i)
                }
                None => (DragKind::Select, Vec::new(), 0),
            };
            self.piano.drag = Some(Drag {
                kind,
                original: notes.to_vec(),
                targets,
                anchor,
                origin: press,
            });
        }
        if let (Some(drag), Some(q)) = (self.piano.drag.clone(), pointer)
            && drag.kind != DragKind::Velocity
        {
            let moved = drag_result(w, &drag, q, snap);
            match drag.kind {
                DragKind::Select => {
                    self.piano.select_rect = Some(Rect::from_two_pos(drag.origin, q));
                }
                _ => {
                    if moved != notes {
                        self.set_notes_preview(channel, moved);
                    }
                }
            }
        }
        if resp.drag_stopped()
            && let Some(drag) = self.piano.drag.take()
            && drag.kind != DragKind::Velocity
        {
            if drag.kind == DragKind::Select {
                if let Some(r) = self.piano.select_rect.take() {
                    self.piano.selected = notes
                        .iter()
                        .filter(|n| note_rect(w, n).intersects(r))
                        .map(|n| (n.start, n.key))
                        .collect();
                }
            } else {
                let moved = notes.to_vec();
                self.set_notes_preview(channel, drag.original.clone());
                if moved != drag.original {
                    // Remember the edited notes' new identities as the selection.
                    let q = pointer.unwrap_or(drag.origin);
                    let edited = drag_result(w, &drag, q, snap);
                    self.piano.selected = drag
                        .targets
                        .iter()
                        .map(|&i| (edited[i].start, edited[i].key))
                        .collect();
                    if drag.kind == DragKind::Resize {
                        self.piano.draw_length = edited[drag.anchor].length;
                    }
                    self.commit_notes(channel, moved);
                }
            }
        }
        if resp.clicked()
            && let Some(q) = pointer
        {
            if over_keys(q) {
                let key = y_key(q.y).clamp(0, i32::from(MAX_KEY)) as u8;
                self.audition_key(channel, key, 100);
            } else if let Some((i, _)) = hit(w, notes, q) {
                let n = notes[i];
                self.piano.selected = vec![(n.start, n.key)];
                self.audition_key(channel, n.key, n.velocity);
            } else if x_tick(w, q.x) < i64::from(length_ticks) {
                let start = snap.floor(x_tick(w, q.x)).max(0) as u32;
                let key = y_key(q.y).clamp(0, i32::from(MAX_KEY)) as u8;
                let note = Note {
                    start,
                    length: self.piano.draw_length,
                    key,
                    velocity: 100,
                };
                let mut out = notes.to_vec();
                out.push(note);
                self.piano.selected = vec![(start, key)];
                self.commit_notes(channel, out);
                self.audition_key(channel, key, note.velocity);
            } else {
                self.piano.selected.clear();
            }
        }
        let latest = ui
            .input(|i| i.pointer.latest_pos())
            .filter(|q| resp.rect.contains(*q))
            .map(|q| q - origin)
            .filter(|q| !over_keys(*q));
        self.erase_notes(ui, channel, latest);

        // Notes. During a move or resize the edited notes have new identities, so
        // highlight them from the drag instead of the stored selection.
        let highlighted: Vec<(u32, u8)> = match (&self.piano.drag, pointer) {
            (Some(d), Some(q)) if matches!(d.kind, DragKind::Move | DragKind::Resize) => {
                let edited = drag_result(w, d, q, snap);
                d.targets
                    .iter()
                    .map(|&i| (edited[i].start, edited[i].key))
                    .collect()
            }
            _ => self.piano.selected.clone(),
        };
        for n in notes {
            let r = note_rect(w, n);
            if !r.intersects(viewport) {
                continue;
            }
            let selected = highlighted.contains(&(n.start, n.key));
            let base = if selected {
                p.accent_ion
            } else {
                p.accent_pulse
            };
            let alpha = 0.45 + 0.55 * f32::from(n.velocity) / 127.0;
            painter.rect_filled(
                to_screen(r),
                CornerRadius::same(3),
                base.gamma_multiply(alpha),
            );
            painter.rect_stroke(
                to_screen(r),
                CornerRadius::same(3),
                Stroke::new(1.0, base),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(r) = self.piano.select_rect {
            painter.rect_filled(
                to_screen(r),
                CornerRadius::ZERO,
                p.accent_ion.gamma_multiply(0.15),
            );
            painter.rect_stroke(
                to_screen(r),
                CornerRadius::ZERO,
                Stroke::new(1.0, p.accent_ion),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(x) = playhead {
            painter.line_segment(
                [
                    pos2(x, viewport.min.y) + origin,
                    pos2(x, viewport.max.y) + origin,
                ],
                Stroke::new(1.5, p.accent_pulse),
            );
        }

        // Sticky keyboard on the left edge of the view.
        let kx = viewport.min.x;
        for key in first..=last {
            let y = key_y(key);
            let r = Rect::from_min_size(pos2(kx, y), vec2(KEYS_W - 2.0, ROW_H));
            let (fill, text) = if is_black(key) {
                (p.bg_base, p.text_muted)
            } else {
                (p.bg_raised, p.text_primary)
            };
            painter.rect_filled(
                to_screen(r.shrink2(vec2(0.0, 0.5))),
                CornerRadius::ZERO,
                fill,
            );
            if key % 12 == 0 {
                painter.text(
                    pos2(kx + 4.0, y + ROW_H / 2.0) + origin,
                    Align2::LEFT_CENTER,
                    key_name(key),
                    FontId::monospace(9.5),
                    text,
                );
            }
        }
        if let Some(q) = hover
            && !over_keys(q)
        {
            let key = y_key(q.y).clamp(0, i32::from(MAX_KEY)) as u8;
            let tip = match hit(w, notes, q) {
                Some((_, true)) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    None
                }
                Some((i, false)) => Some(format!(
                    "{} · vel {}",
                    key_name(notes[i].key),
                    notes[i].velocity
                )),
                None => Some(key_name(key)),
            };
            if let Some(t) = tip {
                painter.text(
                    pos2(kx + KEYS_W + 4.0, viewport.min.y + 4.0) + origin,
                    Align2::LEFT_TOP,
                    t,
                    FontId::monospace(10.0),
                    p.text_muted,
                );
            }
        }
    }

    fn velocity_lane(&mut self, ui: &mut Ui, channel: ChannelId, notes: &[Note]) {
        let p = self.palette;
        let w = self.piano.step_w;
        let width = ui.available_width();
        let (resp, painter) = ui.allocate_painter(vec2(width, LANE_H), Sense::click_and_drag());
        let rect = resp.rect;
        painter.rect_filled(rect, CornerRadius::same(4), p.bg_base);
        painter.text(
            rect.left_top() + vec2(4.0, 4.0),
            Align2::LEFT_TOP,
            "VEL",
            FontId::monospace(9.5),
            p.text_muted,
        );
        let scroll = self.piano.scroll_x;
        let x_of = |tick: u32| rect.left() + tick_x(w, i64::from(tick)) - scroll;
        let inner = rect.shrink2(vec2(0.0, 6.0));
        let painter = painter.with_clip_rect(Rect::from_min_max(
            pos2(rect.left() + KEYS_W, rect.top()),
            rect.max,
        ));
        for n in notes {
            let x = x_of(n.start);
            let h = inner.height() * f32::from(n.velocity) / 127.0;
            let selected = self.piano.selected.contains(&(n.start, n.key));
            let c = if selected {
                p.accent_ion
            } else {
                p.accent_pulse
            };
            painter.line_segment(
                [
                    pos2(x + 1.0, inner.bottom()),
                    pos2(x + 1.0, inner.bottom() - h),
                ],
                Stroke::new(2.0, c),
            );
            painter.circle_filled(pos2(x + 1.0, inner.bottom() - h), 3.0, c);
        }
        let vel_at =
            |y: f32| (((inner.bottom() - y) / inner.height()) * 127.0).clamp(1.0, 127.0) as u8;
        let nearest = |x: f32| {
            notes
                .iter()
                .enumerate()
                .map(|(i, n)| (i, (x_of(n.start) - x).abs()))
                .filter(|(_, d)| *d < w / 2.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        if resp.drag_started()
            && let Some(q) = resp.interact_pointer_pos()
            && let Some(i) = nearest(q.x)
        {
            self.piano.drag = Some(Drag {
                kind: DragKind::Velocity,
                original: notes.to_vec(),
                targets: vec![i],
                anchor: i,
                origin: q,
            });
        }
        if let (Some(drag), Some(q)) = (&self.piano.drag, resp.interact_pointer_pos())
            && drag.kind == DragKind::Velocity
        {
            let mut out = drag.original.clone();
            out[drag.anchor].velocity = vel_at(q.y);
            if out != notes {
                self.set_notes_preview(channel, out);
            }
        }
        if resp.drag_stopped()
            && let Some(drag) = self.piano.drag.take()
        {
            if drag.kind == DragKind::Velocity {
                let edited = notes.to_vec();
                self.set_notes_preview(channel, drag.original.clone());
                if edited != drag.original {
                    self.commit_notes(channel, edited);
                }
            } else {
                self.piano.drag = Some(drag);
            }
        }
        if resp.clicked()
            && let Some(q) = resp.interact_pointer_pos()
            && let Some(i) = nearest(q.x)
        {
            let mut out = notes.to_vec();
            out[i].velocity = vel_at(q.y);
            self.commit_notes(channel, out);
        }
    }
}

/// The note list a drag produces when the pointer is at content position `q`.
fn drag_result(w: f32, drag: &Drag, q: Pos2, snap: Snap) -> Vec<Note> {
    let mut out = drag.original.clone();
    let Some(anchor) = drag.original.get(drag.anchor).copied() else {
        return out;
    };
    let raw = x_tick(w, q.x) - x_tick(w, drag.origin.x);
    match drag.kind {
        DragKind::Move => {
            let new_start = snap.round(i64::from(anchor.start) + raw).max(0);
            let dt = new_start - i64::from(anchor.start);
            let dk = i64::from(y_key(q.y) - y_key(drag.origin.y));
            for &i in &drag.targets {
                let n = &mut out[i];
                n.start = (i64::from(n.start) + dt).max(0) as u32;
                n.key = (i64::from(n.key) + dk).clamp(0, i64::from(MAX_KEY)) as u8;
            }
        }
        DragKind::Resize => {
            let end = i64::from(anchor.start + anchor.length);
            let new_end = snap.round(end + raw);
            let new_len = (new_end - i64::from(anchor.start)).max(i64::from(snap.ticks()));
            let dl = new_len - i64::from(anchor.length);
            for &i in &drag.targets {
                let n = &mut out[i];
                n.length = (i64::from(n.length) + dl).max(1) as u32;
            }
        }
        DragKind::Velocity | DragKind::Select => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(start: u32, length: u32, key: u8) -> Note {
        Note {
            start,
            length,
            key,
            velocity: 100,
        }
    }

    #[test]
    fn coordinates_round_trip() {
        let w = STEP_W;
        for key in [0u8, 60, 127] {
            assert_eq!(y_key(key_y(key) + 1.0), i32::from(key));
        }
        assert_eq!(x_tick(w, tick_x(w, 48) + 0.1), 48);
    }

    #[test]
    fn snap_floor_and_round() {
        assert_eq!(Snap::Step.floor(30), 24);
        assert_eq!(Snap::Step.round(30), 24);
        assert_eq!(Snap::Step.round(37), 48);
        assert_eq!(Snap::Off.round(37), 37);
        assert_eq!(Snap::Beat.floor(-1), -96);
    }

    #[test]
    fn move_snaps_the_anchor_and_shifts_targets_together() {
        let w = STEP_W;
        let drag = Drag {
            kind: DragKind::Move,
            original: vec![note(0, 24, 60), note(24, 24, 62), note(96, 24, 50)],
            targets: vec![0, 1],
            anchor: 0,
            origin: pos2(tick_x(w, 0) + 2.0, key_y(60) + 2.0),
        };
        // Drag ~1.4 steps right and 2 keys up.
        let q = pos2(tick_x(w, 34) + 2.0, key_y(62) + 2.0);
        let out = drag_result(w, &drag, q, Snap::Step);
        assert_eq!((out[0].start, out[0].key), (24, 62));
        assert_eq!((out[1].start, out[1].key), (48, 64));
        assert_eq!(out[2], drag.original[2], "untargeted note unchanged");
    }

    #[test]
    fn resize_keeps_at_least_one_grid_unit() {
        let w = STEP_W;
        let drag = Drag {
            kind: DragKind::Resize,
            original: vec![note(0, 48, 60)],
            targets: vec![0],
            anchor: 0,
            origin: pos2(tick_x(w, 48), key_y(60) + 2.0),
        };
        let out = drag_result(w, &drag, pos2(tick_x(w, -200), key_y(60)), Snap::Step);
        assert_eq!(out[0].length, 24);
        let out = drag_result(w, &drag, pos2(tick_x(w, 70), key_y(60)), Snap::Step);
        assert_eq!(out[0].length, 72);
    }

    #[test]
    fn hit_test_finds_edges() {
        let w = STEP_W;
        let notes = [note(0, 24, 60)];
        let mid = pos2(tick_x(w, 6), key_y(60) + ROW_H / 2.0);
        let edge = pos2(tick_x(w, 24) - 2.0, key_y(60) + ROW_H / 2.0);
        assert_eq!(hit(w, &notes, mid), Some((0, false)));
        assert_eq!(hit(w, &notes, edge), Some((0, true)));
        assert_eq!(hit(w, &notes, pos2(tick_x(w, 40), key_y(60) + 5.0)), None);
    }

    #[test]
    fn key_names() {
        assert_eq!(key_name(60), "C4");
        assert_eq!(key_name(69), "A4");
        assert_eq!(key_name(0), "C-1");
    }
}
