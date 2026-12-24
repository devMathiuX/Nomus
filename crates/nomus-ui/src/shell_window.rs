//! The window frame when Nomus draws its own: the top bar doubles as the title bar, with
//! minimize, maximize and close at its right end, and the window edges resize it.

use egui::{
    Align2, Color32, CursorIcon, FontId, Id, LayerId, Order, Rect, ResizeDirection, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, ViewportCommand, pos2, vec2,
};

use super::Shell;
use crate::i18n::tr;

/// Width of each window button, as in Windows' own title bars.
const BUTTON_W: f32 = 46.0;
/// Fill of the hovered close button, and of the pressed one.
const CLOSE_HOVER: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);
const CLOSE_PRESSED: Color32 = Color32::from_rgb(0x9E, 0x22, 0x16);
/// How far into the window its edges grab the pointer, and how long the corners are.
const EDGE: f32 = 5.0;
const CORNER: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

impl Shell {
    /// Whether Nomus draws the window frame itself (the window has no system title bar).
    pub fn set_own_frame(&mut self, own: bool) {
        self.own_frame = own;
    }

    /// Wraps the top bar's `content` so that its empty parts move the window (double-click
    /// maximizes), and puts the window buttons in the top right corner.
    pub(super) fn title_bar(&mut self, ui: &mut Ui, content: impl FnOnce(&mut Self, &mut Ui)) {
        let window = ui.ctx().content_rect();
        let inner = ui.max_rect();
        // Registered before the content, so every control in the bar stays on top of it.
        // The bar's height is only known afterwards; use the one of the previous frame.
        let id = Id::unique("title_bar");
        let height = ui
            .data(|d| d.get_temp::<f32>(id))
            .unwrap_or(2.0 * (inner.top() - window.top()) + 28.0);
        let bar = Rect::from_min_size(window.min, vec2(window.width(), height));
        let r = ui.interact(bar, id, Sense::click());
        if r.double_clicked() {
            toggle_maximized(ui);
        }
        // Moving starts once the pointer has clearly left the place it went down on, so
        // that clicks and double clicks still work.
        let armed = id.with("armed");
        let (origin, down, moved) = ui.input(|i| {
            let p = &i.pointer;
            let origin = p.primary_pressed().then(|| p.press_origin()).flatten();
            (origin, p.primary_down(), p.is_decidedly_dragging())
        });
        if origin.is_some_and(|at| bar.contains(at) && is_free(ui, id, at)) {
            ui.data_mut(|d| d.insert_temp(armed, true));
        }
        if !down {
            ui.data_mut(|d| d.remove::<bool>(armed));
        } else if moved && ui.data_mut(|d| d.remove_temp::<bool>(armed)).is_some() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let buttons_left = window.right() - 3.0 * BUTTON_W;
        let mut area = inner;
        area.max.x = buttons_left - 6.0;
        let used = ui
            .scope_builder(UiBuilder::new().max_rect(area), |ui| {
                // Labels must not catch the pointer: the bar moves the window there.
                ui.style_mut().interaction.selectable_labels = false;
                ui.shrink_clip_rect(Rect::everything_left_of(area.right()));
                content(self, ui);
            })
            .response
            .rect;
        let height = used.bottom() + (inner.top() - window.top()) - window.top();
        ui.data_mut(|d| d.insert_temp(id, height));

        // The buttons reach the window's corner, past the bar's margins.
        let painter_clip = ui.clip_rect().union(bar);
        ui.set_clip_rect(painter_clip);
        let maximized = is_maximized(ui);
        for (k, button) in [
            WindowButton::Minimize,
            WindowButton::Maximize,
            WindowButton::Close,
        ]
        .into_iter()
        .enumerate()
        {
            let rect = Rect::from_min_size(
                pos2(buttons_left + BUTTON_W * k as f32, bar.top()),
                vec2(BUTTON_W, height),
            );
            self.window_button(ui, rect, button, maximized);
        }
    }

    fn window_button(&self, ui: &mut Ui, rect: Rect, button: WindowButton, maximized: bool) {
        let p = self.palette;
        let name = tr(match button {
            WindowButton::Minimize => "Minimize",
            WindowButton::Maximize if maximized => "Restore window",
            WindowButton::Maximize => "Maximize",
            WindowButton::Close => "Close",
        });
        let r = ui.interact(
            rect,
            Id::unique(("window_button", button as u8)),
            Sense::click(),
        );
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let pressed = r.is_pointer_button_down_on();
        let mut fg = p.text_primary;
        let fill = match (button, r.hovered(), pressed) {
            (_, false, _) => Color32::TRANSPARENT,
            (WindowButton::Close, true, _) => {
                fg = Color32::WHITE;
                if pressed { CLOSE_PRESSED } else { CLOSE_HOVER }
            }
            (_, true, true) => p.line_subtle,
            (_, true, false) => p.bg_raised,
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, fill);
        // Ten-point glyphs with hairline strokes, like the system's.
        let g = Rect::from_center_size(rect.center(), vec2(10.0, 10.0));
        let s = Stroke::new(1.0, fg);
        match button {
            WindowButton::Minimize => {
                painter.hline(g.x_range(), g.center().y, s);
            }
            WindowButton::Maximize if maximized => {
                let front = Rect::from_min_max(g.min + vec2(0.0, 2.0), g.max - vec2(2.0, 0.0));
                painter.rect_stroke(front, 1.0, s, StrokeKind::Inside);
                painter.line(
                    vec![
                        pos2(g.left() + 2.0, g.top() + 2.0),
                        g.left_top() + vec2(2.0, 0.5),
                        g.right_top() + vec2(-0.5, 0.5),
                        g.right_bottom() + vec2(-0.5, -2.0),
                        g.right_bottom() - vec2(2.0, 2.0),
                    ],
                    s,
                );
            }
            WindowButton::Maximize => {
                painter.rect_stroke(g, 1.0, s, StrokeKind::Inside);
            }
            WindowButton::Close => {
                painter.line_segment([g.left_top(), g.right_bottom()], s);
                painter.line_segment([g.right_top(), g.left_bottom()], s);
            }
        }
        if r.clicked() {
            match button {
                WindowButton::Minimize => {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true))
                }
                WindowButton::Maximize => toggle_maximized(ui),
                WindowButton::Close => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
            }
        }
        r.on_hover_text(name);
    }

    /// The project's name (with a dot while it has unsaved changes), centred in the free
    /// part of the bar. Left out when there is no room for it.
    pub(super) fn window_title(&self, ui: &Ui) {
        let rect = ui.available_rect_before_wrap().shrink2(vec2(12.0, 0.0));
        if rect.width() < 60.0 {
            return;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            self.project_title(),
            FontId::proportional(13.0),
            self.palette.text_muted,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
        let galley = ui.painter().layout_job(job);
        let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
        ui.painter().galley(at.min, galley, self.palette.text_muted);
    }
}

fn is_maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false))
}

fn toggle_maximized(ui: &Ui) {
    let maximized = is_maximized(ui);
    ui.ctx()
        .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
}

/// Whether nothing but the bar itself (`bar`) reacts to the pointer at `at`: no control of
/// the bar, no menu or window over it, and not the window's border.
fn is_free(ui: &Ui, bar: Id, at: egui::Pos2) -> bool {
    let layer = ui.layer_id();
    let covered = ui.ctx().layer_id_at(at).is_some_and(|top| top != layer);
    let on_control = ui.ctx().viewport(|v| {
        v.prev_pass.widgets.get_layer(layer).any(|w| {
            w.id != bar && w.sense.interactive() && w.enabled && w.interact_rect.contains(at)
        })
    });
    !covered && !on_control && pressed_border(ui.ctx()).is_none()
}

/// The part of the window's border under `pos`, if any.
fn border_at(window: Rect, pos: egui::Pos2) -> Option<ResizeDirection> {
    if !window.contains(pos) || window.shrink(EDGE).contains(pos) {
        return None;
    }
    let near = |d: f32| d < CORNER;
    let (w, e) = (near(pos.x - window.left()), near(window.right() - pos.x));
    let (n, s) = (near(pos.y - window.top()), near(window.bottom() - pos.y));
    Some(match (n, s, w, e) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

/// Whether the window is at a size its edges cannot change.
fn is_fixed(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false)
    })
}

/// The border the primary button went down on this frame, if any. Goes by where the press
/// started: in a quick drag the pointer has already left the border by the end of the frame.
fn pressed_border(ctx: &egui::Context) -> Option<ResizeDirection> {
    if is_fixed(ctx) {
        return None;
    }
    let origin = ctx.input(|i| {
        let p = &i.pointer;
        p.primary_pressed().then(|| p.press_origin()).flatten()
    })?;
    border_at(ctx.content_rect(), origin)
}

/// Makes the window's edges resize it, above everything else in the window.
pub(super) fn resize_borders(ctx: &egui::Context) {
    if is_fixed(ctx) {
        return;
    }
    let window = ctx.content_rect();
    // Four strips on the topmost layer, so nothing below an edge reacts to it.
    let strips = [
        window.with_max_y(window.top() + EDGE),
        window.with_min_y(window.bottom() - EDGE),
        window.with_max_x(window.left() + EDGE),
        window.with_min_x(window.right() - EDGE),
    ];
    for (k, strip) in strips.into_iter().enumerate() {
        let id = Id::unique(("window_border", k));
        let r = egui::Area::new(id)
            .order(Order::Tooltip)
            .fixed_pos(strip.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.allocate_exact_size(strip.size(), Sense::click_and_drag())
                    .1
            })
            .inner;
        ctx.move_to_top(LayerId::new(Order::Tooltip, id));
        let Some(pos) = r.interact_pointer_pos().or_else(|| r.hover_pos()) else {
            continue;
        };
        let Some(direction) = border_at(window, pos) else {
            continue;
        };
        ctx.set_cursor_icon(match direction {
            ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
            ResizeDirection::West | ResizeDirection::East => CursorIcon::ResizeHorizontal,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
            ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
        });
    }
    if let Some(direction) = pressed_border(ctx) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borders_resize_and_the_inside_does_not() {
        let w = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let at = |x, y| border_at(w, pos2(x, y));
        assert_eq!(at(400.0, 300.0), None);
        assert_eq!(at(400.0, 6.0), None);
        assert_eq!(at(400.0, 1.0), Some(ResizeDirection::North));
        assert_eq!(at(400.0, 599.0), Some(ResizeDirection::South));
        assert_eq!(at(1.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(799.0, 300.0), Some(ResizeDirection::East));
        // Corners reach further along each edge than the edge is thick.
        assert_eq!(at(10.0, 1.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(799.0, 10.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(1.0, 590.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(790.0, 599.0), Some(ResizeDirection::SouthEast));
    }

    /// Runs the whole window with the pointer pressed at `at`, then dragged a little, and
    /// returns the commands it sent about moving or resizing. When `quick`, the press and the
    /// first move arrive in the same frame.
    fn press_and_drag(at: egui::Pos2, quick: bool) -> Vec<ViewportCommand> {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.set_own_frame(true);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let to = at + vec2(20.0, 20.0);
        let frames = [
            vec![],
            vec![],
            vec![egui::Event::PointerMoved(at)],
            if quick {
                vec![button(at, true), egui::Event::PointerMoved(to)]
            } else {
                vec![button(at, true)]
            },
            vec![egui::Event::PointerMoved(to)],
            vec![button(to, false)],
        ];
        let mut sent = Vec::new();
        for (k, events) in frames.into_iter().enumerate() {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 760.0))),
                time: Some(k as f64 * 0.1),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| shell.ui(ui));
            out.textures_delta.clear();
            sent.extend(
                out.viewport_output
                    .into_values()
                    .flat_map(|v| v.commands)
                    .filter(|c| {
                        matches!(
                            c,
                            ViewportCommand::StartDrag | ViewportCommand::BeginResize(_)
                        )
                    }),
            );
        }
        sent
    }

    #[test]
    fn edges_resize_the_window_and_the_bar_moves_it() {
        use ViewportCommand::{BeginResize, StartDrag};
        for (x, y, expected) in [
            (640.0, 2.0, vec![BeginResize(ResizeDirection::North)]),
            (500.0, 758.0, vec![BeginResize(ResizeDirection::South)]),
            (2.0, 300.0, vec![BeginResize(ResizeDirection::West)]),
            (1278.0, 300.0, vec![BeginResize(ResizeDirection::East)]),
            (1278.0, 2.0, vec![BeginResize(ResizeDirection::NorthEast)]),
            (2.0, 2.0, vec![BeginResize(ResizeDirection::NorthWest)]),
            (1278.0, 758.0, vec![BeginResize(ResizeDirection::SouthEast)]),
            // The free part of the bar, and the clock in it.
            (820.0, 22.0, vec![StartDrag]),
            (600.0, 22.0, vec![StartDrag]),
            // Play, and the close button.
            (138.0, 22.0, vec![]),
            (1257.0, 22.0, vec![]),
        ] {
            for quick in [false, true] {
                let sent = press_and_drag(pos2(x, y), quick);
                assert_eq!(sent, expected, "at {x}, {y}, quick: {quick}");
            }
        }
    }
}
