//! Small Nomus-styled widgets: minimal arc knobs, step cells and transport glyphs.

use std::f32::consts::PI;

use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::theme::Palette;

/// Outcome of interacting with a [`knob`] this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KnobEdit {
    /// Nothing happened.
    None,
    /// The value is being dragged; preview `value` without recording history.
    Preview(f32),
    /// The gesture finished: commit `to`, restoring `from` first so undo returns there.
    Commit {
        /// Value when the gesture started.
        from: f32,
        /// Final value.
        to: f32,
    },
}

/// Vertical-drag editing shared by knobs and faders: `travel` points cover the range.
fn drag_edit(
    ui: &Ui,
    response: &Response,
    value: f32,
    (lo, hi): (f32, f32),
    default: f32,
    travel: f32,
) -> KnobEdit {
    let id = response.id.with("start");
    let mut edit = KnobEdit::None;
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, value));
    }
    if response.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) {
            0.2
        } else {
            1.0
        };
        let delta = -response.drag_delta().y * (hi - lo) / travel * fine;
        edit = KnobEdit::Preview((value + delta).clamp(lo, hi));
    }
    if response.drag_stopped() {
        let from = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(value);
        edit = KnobEdit::Commit { from, to: value };
    }
    if response.double_clicked() {
        edit = KnobEdit::Commit {
            from: value,
            to: default,
        };
    }
    edit
}

/// A vertical fader: a groove with a cap in `cap`'s colour and a mark at `default`. Drag
/// to change; double-click resets to `default`.
pub fn fader(
    ui: &mut Ui,
    palette: &Palette,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    size: egui::Vec2,
    cap: Color32,
) -> (Response, KnobEdit) {
    const CAP_H: f32 = 12.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let travel = (rect.height() - CAP_H).max(1.0);
    let edit = drag_edit(ui, &response, value, (lo, hi), default, travel);
    let y = |v: f32| {
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        rect.bottom() - CAP_H * 0.5 - t * travel
    };
    let painter = ui.painter();
    let cx = rect.center().x;
    let groove = Rect::from_center_size(rect.center(), vec2(3.0, rect.height()));
    painter.rect_filled(groove, CornerRadius::same(1), palette.bg_deep);
    painter.line_segment(
        [pos2(cx - 8.0, y(default)), pos2(cx + 8.0, y(default))],
        Stroke::new(1.0, palette.line_subtle),
    );
    let cap_rect = Rect::from_center_size(pos2(cx, y(value)), vec2(rect.width() - 4.0, CAP_H));
    let fill = if response.hovered() || response.dragged() {
        cap
    } else {
        cap.gamma_multiply(0.85)
    };
    painter.rect_filled(cap_rect, CornerRadius::same(3), palette.bg_surface);
    painter.rect_filled(cap_rect, CornerRadius::same(3), fill);
    painter.line_segment(
        [
            cap_rect.left_center() + vec2(3.0, 0.0),
            cap_rect.right_center() - vec2(3.0, 0.0),
        ],
        Stroke::new(1.5, palette.bg_deep),
    );
    (response, edit)
}

/// A small lettered switch (M, S, FX), filled with `on_color` while on.
pub fn chip(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    on: bool,
    on_color: Color32,
    size: egui::Vec2,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if on {
        on_color.gamma_multiply(0.85)
    } else if response.hovered() {
        palette.line_subtle
    } else {
        palette.bg_surface
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), fill);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(9.5),
        if on {
            palette.bg_base
        } else {
            palette.text_muted
        },
    );
    response
}

/// An on/off light: a filled dot while on, a hollow ring while off.
pub fn power(ui: &mut Ui, palette: &Palette, on: bool, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let painter = ui.painter();
    let r = size * 0.28;
    if response.hovered() {
        painter.circle_filled(rect.center(), size * 0.5, palette.line_subtle);
    }
    if on {
        painter.circle_filled(
            rect.center(),
            size * 0.42,
            palette.accent_pulse.gamma_multiply(0.3),
        );
        painter.circle_filled(rect.center(), r, palette.accent_ion);
    } else {
        painter.circle_stroke(rect.center(), r, Stroke::new(1.5, palette.text_muted));
    }
    response
}

/// A minimal 270° arc knob. Drag vertically to change; double-click resets to `default`.
pub fn knob(
    ui: &mut Ui,
    palette: &Palette,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    diameter: f32,
) -> (Response, KnobEdit) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(diameter, diameter), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let edit = drag_edit(ui, &response, value, (lo, hi), default, 150.0);

    let t = ((value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let c = rect.center();
    let r = diameter * 0.5 - 2.0;
    let start = 0.75 * PI; // 270° sweep from bottom-left to bottom-right.
    let arc = |from: f32, to: f32| -> Vec<Pos2> {
        let n = 24;
        (0..=n)
            .map(|i| {
                let a = from + (to - from) * i as f32 / n as f32;
                c + vec2(a.cos(), a.sin()) * r
            })
            .collect()
    };
    let painter = ui.painter();
    let width = (diameter * 0.12).max(2.0);
    painter.add(Shape::line(
        arc(start, start + 1.5 * PI),
        Stroke::new(width, palette.bg_raised),
    ));
    if t > 0.0 {
        let color = if response.hovered() || response.dragged() {
            palette.accent_pulse
        } else {
            palette.accent_pulse.gamma_multiply(0.85)
        };
        painter.add(Shape::line(
            arc(start, start + 1.5 * PI * t),
            Stroke::new(width, color),
        ));
    }
    let a = start + 1.5 * PI * t;
    painter.line_segment(
        [c, c + vec2(a.cos(), a.sin()) * r * 0.6],
        Stroke::new(1.5, palette.text_primary),
    );
    (response, edit)
}

/// Outcome of interacting with a [`step_cell`] this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepEdit {
    /// Nothing happened.
    None,
    /// Left click: toggle the step.
    Toggle,
    /// Right-drag in progress: preview this velocity.
    PreviewVelocity(u8),
    /// Right-drag finished: commit `to`, restoring `from` first so undo returns there.
    CommitVelocity {
        /// Velocity when the drag started.
        from: u8,
        /// Final velocity.
        to: u8,
    },
}

/// A single step cell. Click toggles; right-drag up/down sets velocity (lit steps).
/// The lit fill's height shows velocity; `playhead` outlines the current column.
pub fn step_cell(
    ui: &mut Ui,
    palette: &Palette,
    size: egui::Vec2,
    on: bool,
    velocity: u8,
    group_alt: bool,
    playhead: bool,
) -> (Response, StepEdit) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let start_id = response.id.with("vel");
    let mut edit = StepEdit::None;
    if response.clicked() {
        edit = StepEdit::Toggle;
    } else if on && response.dragged_by(egui::PointerButton::Secondary) {
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(start_id, velocity));
        }
        let delta = -response.drag_delta().y;
        let v = (f32::from(velocity) + delta).round().clamp(1.0, 127.0) as u8;
        edit = StepEdit::PreviewVelocity(v);
    } else if on && response.drag_stopped_by(egui::PointerButton::Secondary) {
        let from = ui.data(|d| d.get_temp::<u8>(start_id)).unwrap_or(velocity);
        edit = StepEdit::CommitVelocity { from, to: velocity };
    }

    let painter = ui.painter();
    let off = if group_alt {
        palette.bg_raised
    } else {
        palette.line_subtle.gamma_multiply(0.6)
    };
    let radius = CornerRadius::same(4);
    if on {
        painter.rect_filled(rect, radius, palette.accent_pulse.gamma_multiply(0.28));
        let t = f32::from(velocity) / 127.0;
        let mut lit = rect;
        lit.set_top(rect.bottom() - rect.height() * t);
        painter.rect_filled(lit, radius, palette.accent_pulse);
    } else {
        painter.rect_filled(
            rect,
            radius,
            if response.hovered() {
                palette.line_subtle
            } else {
                off
            },
        );
    }
    if playhead {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.5, palette.text_primary),
            egui::StrokeKind::Inside,
        );
    }
    (response, edit)
}

/// Transport glyphs, drawn as shapes so no icon font is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// ▶
    Play,
    /// ■
    Stop,
    /// ●
    Record,
    /// Metronome (a tick on a small pyramid).
    Metronome,
    /// Gear (settings).
    Gear,
    /// Folder.
    Folder,
    /// Arrow up (parent folder).
    Up,
    /// Four dots growing (count-in).
    CountIn,
    /// A window with its bottom part filled (bottom panel).
    Dock,
    /// Pencil: the Playlist's draw tool.
    Pencil,
    /// Knife: the slice tool.
    Slice,
    /// Crossed-out speaker: the mute tool.
    Mute,
    /// Dashed box: the select tool.
    Select,
    /// Eraser: the delete tool.
    Erase,
    /// A page with an arrow: follow the playhead.
    Follow,
    /// Question mark: help.
    Help,
    /// Plus.
    Plus,
    /// Bars of different heights: the velocity graph.
    Graph,
    /// A magnet: snap.
    Magnet,
    /// Chevron down: opens a menu.
    Down,
}

/// A square icon button drawing `glyph`: no border, a subtle fill on hover; `active`
/// tints it with the accent (green for play, red for record).
pub fn glyph_button(
    ui: &mut Ui,
    palette: &Palette,
    glyph: Glyph,
    active: bool,
    size: f32,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let painter = ui.painter();
    let tint = match glyph {
        Glyph::Record => palette.state_clip,
        Glyph::Play => palette.state_play,
        _ => palette.accent_pulse,
    };
    let bg = if active {
        tint.gamma_multiply(0.22)
    } else if response.hovered() {
        palette.line_subtle
    } else {
        palette.bg_raised
    };
    painter.rect_filled(rect, CornerRadius::same(6), bg);
    let fg = match (glyph, active) {
        (Glyph::Record | Glyph::Play, true) => tint,
        (_, true) => palette.accent_ion,
        _ => palette.text_primary,
    };
    paint_glyph(painter, glyph, rect.shrink(size * 0.3), fg);
    response
}

/// A thin vertical divider between toolbar groups.
pub fn divider(ui: &mut Ui, palette: &Palette, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, height), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [pos2(x, rect.top()), pos2(x, rect.bottom())],
        Stroke::new(1.0, palette.line_subtle),
    );
}

/// Draws `glyph` inside `inner` in `fg`.
#[allow(clippy::too_many_lines)] // one arm per glyph
fn paint_glyph(painter: &egui::Painter, glyph: Glyph, inner: Rect, fg: Color32) {
    match glyph {
        Glyph::Play => {
            let pts = vec![
                inner.left_top(),
                pos2(inner.right(), inner.center().y),
                inner.left_bottom(),
            ];
            painter.add(Shape::convex_polygon(pts, fg, Stroke::NONE));
        }
        Glyph::Stop => {
            painter.rect_filled(inner, CornerRadius::same(1), fg);
        }
        Glyph::Record => {
            painter.circle_filled(inner.center(), inner.width() * 0.5, fg);
        }
        Glyph::Metronome => {
            let w = inner.width();
            let body = vec![
                pos2(inner.center().x - w * 0.22, inner.top()),
                pos2(inner.center().x + w * 0.22, inner.top()),
                pos2(inner.right(), inner.bottom()),
                pos2(inner.left(), inner.bottom()),
            ];
            painter.add(Shape::convex_polygon(
                body,
                Color32::TRANSPARENT,
                Stroke::new(1.5, fg),
            ));
            painter.line_segment(
                [
                    pos2(inner.center().x, inner.bottom() - 1.0),
                    pos2(inner.right() + w * 0.15, inner.top()),
                ],
                Stroke::new(1.5, fg),
            );
        }
        Glyph::Gear => {
            let c = inner.center();
            let r = inner.width() * 0.5;
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([c + d * r * 0.55, c + d * r * 1.05], Stroke::new(2.5, fg));
            }
            painter.circle_stroke(c, r * 0.62, Stroke::new(2.0, fg));
            painter.circle_filled(c, r * 0.22, fg);
        }
        Glyph::Folder => {
            let tab = Rect::from_min_size(
                inner.left_top() + vec2(0.0, inner.height() * 0.08),
                vec2(inner.width() * 0.45, inner.height() * 0.2),
            );
            painter.rect_filled(tab, CornerRadius::same(1), fg);
            let body = Rect::from_min_max(
                pos2(inner.left(), inner.top() + inner.height() * 0.22),
                inner.right_bottom(),
            );
            painter.rect_filled(body, CornerRadius::same(1), fg);
        }
        Glyph::Up => {
            let c = inner.center_top();
            painter.line_segment([c, inner.center_bottom()], Stroke::new(1.8, fg));
            painter.line_segment(
                [c, pos2(inner.left(), inner.top() + inner.height() * 0.45)],
                Stroke::new(1.8, fg),
            );
            painter.line_segment(
                [c, pos2(inner.right(), inner.top() + inner.height() * 0.45)],
                Stroke::new(1.8, fg),
            );
        }
        Glyph::CountIn => {
            for k in 0..4 {
                let x = inner.left() + inner.width() * (k as f32 + 0.5) / 4.0;
                let r = inner.width() * (0.06 + 0.025 * k as f32);
                painter.circle_filled(pos2(x, inner.center().y), r, fg);
            }
        }
        Glyph::Dock => {
            painter.rect_stroke(
                inner,
                CornerRadius::same(1),
                Stroke::new(1.5, fg),
                egui::StrokeKind::Inside,
            );
            let bottom = Rect::from_min_max(
                pos2(inner.left(), inner.top() + inner.height() * 0.55),
                inner.right_bottom(),
            );
            painter.rect_filled(bottom, CornerRadius::same(1), fg);
        }
        Glyph::Pencil => {
            let s = Stroke::new(1.8, fg);
            let (a, b) = (inner.right_top(), inner.left_bottom() + vec2(2.5, -2.5));
            painter.line_segment([a, b], Stroke::new(3.2, fg));
            painter.add(Shape::convex_polygon(
                vec![
                    b + vec2(-1.2, -1.2),
                    b + vec2(1.2, 1.2),
                    inner.left_bottom(),
                ],
                fg,
                s,
            ));
        }
        Glyph::Slice => {
            let s = Stroke::new(1.6, fg);
            let c = inner.center();
            let w = inner.width();
            // A blade over a dashed cut line.
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(inner.left(), inner.top() + w * 0.1),
                    pos2(inner.right(), inner.top() + w * 0.1),
                    pos2(inner.right() - w * 0.15, c.y),
                    pos2(inner.left() + w * 0.25, c.y),
                ],
                fg,
                Stroke::NONE,
            ));
            for k in 0..3 {
                let y = c.y + w * (0.12 + 0.16 * k as f32);
                painter.line_segment([pos2(c.x, y), pos2(c.x, y + w * 0.08)], s);
            }
        }
        Glyph::Mute => {
            let s = Stroke::new(1.6, fg);
            let w = inner.width();
            let cy = inner.center().y;
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(inner.left(), cy - w * 0.15),
                    pos2(inner.left() + w * 0.2, cy - w * 0.15),
                    pos2(inner.left() + w * 0.5, cy - w * 0.45),
                    pos2(inner.left() + w * 0.5, cy + w * 0.45),
                    pos2(inner.left() + w * 0.2, cy + w * 0.15),
                    pos2(inner.left(), cy + w * 0.15),
                ],
                fg,
                Stroke::NONE,
            ));
            let x = inner.left() + w * 0.65;
            painter.line_segment(
                [pos2(x, cy - w * 0.2), pos2(inner.right(), cy + w * 0.2)],
                s,
            );
            painter.line_segment(
                [pos2(x, cy + w * 0.2), pos2(inner.right(), cy - w * 0.2)],
                s,
            );
        }
        Glyph::Select => {
            let s = Stroke::new(1.4, fg);
            let r = inner;
            let dash = |a: Pos2, b: Pos2| {
                let n = 3;
                for k in 0..n {
                    let t0 = k as f32 / n as f32;
                    let t1 = t0 + 0.6 / n as f32;
                    painter.line_segment([a.lerp(b, t0), a.lerp(b, t1)], s);
                }
            };
            dash(r.left_top(), r.right_top());
            dash(r.right_top(), r.right_bottom());
            dash(r.right_bottom(), r.left_bottom());
            dash(r.left_bottom(), r.left_top());
        }
        Glyph::Erase => {
            let w = inner.width();
            let c = inner.center();
            let d = vec2(w * 0.32, -w * 0.32);
            let n = vec2(w * 0.2, w * 0.2);
            painter.add(Shape::convex_polygon(
                vec![c - d - n, c + d - n, c + d + n, c - d + n],
                Color32::TRANSPARENT,
                Stroke::new(1.5, fg),
            ));
            // The rubber end, filled.
            painter.add(Shape::convex_polygon(
                vec![c - d - n, c - n, c + n, c - d + n],
                fg,
                Stroke::NONE,
            ));
            painter.line_segment(
                [inner.left_bottom(), inner.right_bottom()],
                Stroke::new(1.2, fg),
            );
        }
        Glyph::Follow => {
            let s = Stroke::new(1.6, fg);
            let w = inner.width();
            let x = inner.left() + w * 0.25;
            painter.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], s);
            let cy = inner.center().y;
            painter.line_segment([pos2(x + w * 0.15, cy), pos2(inner.right(), cy)], s);
            painter.line_segment(
                [
                    pos2(inner.right(), cy),
                    pos2(inner.right() - w * 0.25, cy - w * 0.25),
                ],
                s,
            );
            painter.line_segment(
                [
                    pos2(inner.right(), cy),
                    pos2(inner.right() - w * 0.25, cy + w * 0.25),
                ],
                s,
            );
        }
        Glyph::Help => {
            painter.text(
                inner.center(),
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(inner.height() * 1.5),
                fg,
            );
        }
        Glyph::Plus => {
            let s = Stroke::new(1.8, fg);
            painter.line_segment([inner.center_top(), inner.center_bottom()], s);
            painter.line_segment([inner.left_center(), inner.right_center()], s);
        }
        Glyph::Down => {
            let s = Stroke::new(1.6, fg);
            let tip = inner.center() + vec2(0.0, inner.height() * 0.25);
            let d = vec2(inner.width() * 0.5, -inner.height() * 0.5);
            painter.line_segment([tip, tip + d], s);
            painter.line_segment([tip, tip + vec2(-d.x, d.y)], s);
        }
        Glyph::Graph => {
            let w = inner.width() / 4.0;
            for (k, h) in [0.5f32, 0.9, 0.35, 0.7].into_iter().enumerate() {
                let x = inner.left() + w * k as f32;
                let r = Rect::from_min_max(
                    pos2(x + 1.0, inner.bottom() - inner.height() * h),
                    pos2(x + w - 1.0, inner.bottom()),
                );
                painter.rect_filled(r, CornerRadius::same(1), fg);
            }
        }
        Glyph::Magnet => {
            let s = Stroke::new(2.2, fg);
            let c = inner.center();
            let r = inner.width() * 0.4;
            painter.add(Shape::Path(egui::epaint::PathShape::line(
                (0..=12)
                    .map(|k| {
                        let a = std::f32::consts::PI * k as f32 / 12.0;
                        pos2(c.x - r * a.cos(), c.y + r * a.sin())
                    })
                    .collect(),
                s,
            )));
            painter.line_segment([pos2(c.x - r, c.y), pos2(c.x - r, inner.top())], s);
            painter.line_segment([pos2(c.x + r, c.y), pos2(c.x + r, inner.top())], s);
        }
    }
}

/// A small square toggle "LED" used for mute/solo indicators.
pub fn led(ui: &mut Ui, on: bool, on_color: Color32, palette: &Palette, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let fill = if on {
        on_color
    } else if response.hovered() {
        palette.line_subtle
    } else {
        palette.bg_raised
    };
    ui.painter().rect_filled(
        Rect::from_center_size(rect.center(), vec2(size, size) * 0.8),
        CornerRadius::same(2),
        fill,
    );
    response
}

/// A compact stereo peak meter (two horizontal bars). Levels are linear amplitudes.
pub fn peak_meter(ui: &mut Ui, palette: &Palette, levels: [f32; 2], size: egui::Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    let gap = 2.0;
    let h = (rect.height() - gap) * 0.5;
    for (i, level) in levels.into_iter().enumerate() {
        let top = rect.top() + i as f32 * (h + gap);
        let bar = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), h));
        painter.rect_filled(bar, CornerRadius::same(1), palette.bg_raised);
        // Map −48..0 dBFS onto the bar.
        let db = 20.0 * level.max(1e-6).log10();
        let t = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
        let color = if level >= 1.0 {
            palette.state_clip
        } else if db > -6.0 {
            palette.state_warn
        } else {
            palette.accent_pulse
        };
        if t > 0.0 {
            let fill = Rect::from_min_size(bar.min, vec2(bar.width() * t, h));
            painter.rect_filled(fill, CornerRadius::same(1), color);
        }
    }
    response
}
