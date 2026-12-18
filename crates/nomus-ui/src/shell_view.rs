//! Mouse navigation shared by the scrolling editors (Playlist, Piano Roll), laid out the
//! way FL Studio users expect it:
//!
//! - Ctrl/Cmd + mouse wheel zooms horizontally around the mouse cursor;
//! - Page Up / Page Down zoom in and out around the centre of the view;
//! - holding the middle mouse button and dragging pans the view;
//! - the plain wheel scrolls vertically and Shift + wheel horizontally (egui's default).

use egui::{CursorIcon, Key, PointerButton, Rect, Ui, Vec2, vec2};

/// Zoom factor of one Page Up / Page Down press.
const KEY_ZOOM: f32 = 1.25;

/// Horizontal zoom limits of one editor, and where time zero sits in its content.
#[derive(Debug, Clone, Copy)]
pub(super) struct ZoomRange {
    pub min: f32,
    pub max: f32,
    /// Content x of the start of the timeline (the width of the sticky header column).
    pub origin: f32,
}

/// What a scrolling editor needs to remember between frames for zooming and panning.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ViewNav {
    /// Scroll offset reported by the scroll area last frame.
    offset: Vec2,
    /// The middle button was pressed over this view and is still held.
    panning: bool,
    /// Offset still to reach, and how many more frames to try. A scroll area clamps a
    /// new offset to last frame's content size, so after zooming in the target may only
    /// be reachable once the wider content has been laid out.
    pending: Option<(Vec2, u8)>,
}

impl ViewNav {
    /// Reads this frame's navigation input over `area` (the scroll area's screen rect),
    /// updates `step_w` (the zoom) and returns the scroll offset the scroll area must
    /// jump to, if any. Call it before laying out the content, so the content size
    /// already uses the new zoom.
    pub(super) fn input(
        &mut self,
        ui: &Ui,
        area: Rect,
        step_w: &mut f32,
        range: ZoomRange,
    ) -> Option<Vec2> {
        let keyboard_free = ui.memory(|m| m.focused().is_none());
        let (hover, wheel_zoom, delta, middle_down, middle_pressed, key_zoom) = ui.input(|i| {
            let mut key_zoom = 1.0;
            if keyboard_free && i.modifiers.is_none() {
                if i.key_pressed(Key::PageUp) {
                    key_zoom *= KEY_ZOOM;
                }
                if i.key_pressed(Key::PageDown) {
                    key_zoom /= KEY_ZOOM;
                }
            }
            (
                i.pointer.hover_pos(),
                i.zoom_delta(),
                i.pointer.delta(),
                i.pointer.middle_down(),
                i.pointer.button_pressed(PointerButton::Middle),
                key_zoom,
            )
        });
        let over = hover.filter(|q| area.contains(*q));
        let mut out = None;

        let (factor, anchor) = match over {
            Some(q) if (wheel_zoom - 1.0).abs() > f32::EPSILON => (wheel_zoom, q.x),
            Some(_) if (key_zoom - 1.0).abs() > f32::EPSILON => (key_zoom, area.center().x),
            _ => (1.0, area.center().x),
        };
        if (factor - 1.0).abs() > f32::EPSILON {
            let old = *step_w;
            let new = (old * factor).clamp(range.min, range.max);
            if (new - old).abs() > f32::EPSILON {
                let x = zoom_offset(self.offset.x, anchor - area.left(), old, new, range.origin);
                *step_w = new;
                out = Some(vec2(x, self.offset.y));
            }
        }

        // The press frame's delta is movement from before the press: skip it.
        let was_panning = self.panning && middle_down;
        if middle_pressed && over.is_some() {
            self.panning = true;
        }
        if !middle_down {
            self.panning = false;
        }
        if self.panning {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if was_panning && delta != Vec2::ZERO {
                let base = out.unwrap_or(self.offset);
                out = Some((base - delta).max(Vec2::ZERO));
            }
        }
        if let Some(o) = out {
            self.offset = o;
            self.pending = Some((o, 3));
        } else if let Some((o, _)) = self.pending {
            out = Some(o);
        }
        if out.is_some() {
            ui.ctx().request_repaint();
        }
        out
    }

    /// Scroll offset of the view, as of last frame.
    pub(super) fn offset(&self) -> Vec2 {
        self.offset
    }

    /// Records where the scroll area ended up this frame.
    pub(super) fn remember(&mut self, offset: Vec2) {
        match self.pending {
            Some((target, tries)) if tries > 0 && (target - offset).length() > 0.5 => {
                self.pending = Some((target, tries - 1));
            }
            _ => {
                self.pending = None;
                self.offset = offset;
            }
        }
    }

    /// Zoom needed to show `steps` steps in a view `width` points wide.
    pub(super) fn fit(width: f32, steps: f32, range: ZoomRange) -> f32 {
        ((width - range.origin).max(1.0) / steps.max(1.0)).clamp(range.min, range.max)
    }
}

/// New horizontal scroll offset that keeps the timeline point under `cursor` (points
/// from the left of the view) still when the step width goes from `old` to `new`.
fn zoom_offset(offset: f32, cursor: f32, old: f32, new: f32, origin: f32) -> f32 {
    let steps = (offset + cursor - origin) / old;
    (origin + steps * new - cursor).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        // Header 64 pt wide, 8 pt per step, scrolled 400 pt, cursor 300 pt in: the
        // cursor is over step (400 + 300 - 64) / 8 = 79.5.
        let x = zoom_offset(400.0, 300.0, 8.0, 16.0, 64.0);
        let under = (x + 300.0 - 64.0) / 16.0;
        assert!((under - 79.5).abs() < 1e-4);
        // Zooming out near the start never scrolls before zero.
        assert!(zoom_offset(10.0, 20.0, 8.0, 2.0, 64.0) >= 0.0);
    }

    #[test]
    fn fit_shows_the_whole_song() {
        let range = ZoomRange {
            min: 1.0,
            max: 48.0,
            origin: 64.0,
        };
        assert!((ViewNav::fit(1064.0, 100.0, range) - 10.0).abs() < 1e-4);
        assert!((ViewNav::fit(1064.0, 100_000.0, range) - 1.0).abs() < 1e-4);
    }
}
