//! Automation clips: creating them from the Channel Rack, drawing their curves in the
//! Playlist and editing their points.

use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use nomus_core::{
    AUTOMATION_MAX, AutomationPoint, AutomationTarget, ChannelId, Clip, ClipSource, Command,
    PLAYLIST_TRACKS, PluginOwner, TICKS_PER_STEP, normalize_points,
};

use super::Shell;

/// Point handle radius in the editor, in points.
const HANDLE: f32 = 5.0;

/// The automation clip being edited, by `(track, start)` (stable while points change),
/// and the gesture in progress.
#[derive(Debug, Default)]
pub(super) struct AutomationState {
    pub(super) editing: Option<(u16, u32)>,
    /// Points when the current drag began, and the index of the dragged point.
    drag: Option<(Vec<AutomationPoint>, usize)>,
}

/// Human name of an automation target.
pub(super) fn target_name(project: &nomus_core::Project, target: AutomationTarget) -> String {
    let channel = |id: ChannelId| {
        project
            .channel(id)
            .map_or_else(|| "?".to_owned(), |c| c.name.clone())
    };
    match target {
        AutomationTarget::ChannelVolume(id) => format!("{} · Volume", channel(id)),
        AutomationTarget::ChannelPan(id) => format!("{} · Pan", channel(id)),
        AutomationTarget::MixerVolume(0) => "Master · Volume".to_owned(),
        AutomationTarget::MixerVolume(t) => project.mixer.track(t).map_or_else(
            || format!("Insert {t} · Volume"),
            |m| format!("{} · Volume", m.name),
        ),
        AutomationTarget::PluginParam { owner, param } => {
            format!("{} · Parameter {param}", owner_name(project, owner))
        }
    }
}

/// Human name of a plugin's place: its channel, or its mixer track and effect.
fn owner_name(project: &nomus_core::Project, owner: PluginOwner) -> String {
    match owner {
        PluginOwner::Channel(id) => project
            .channel(id)
            .map_or_else(|| "?".to_owned(), |c| c.name.clone()),
        PluginOwner::Slot { track, slot } => project.mixer.track(track).map_or_else(
            || "?".to_owned(),
            |t| {
                let fx = t
                    .effects
                    .get(usize::from(slot))
                    .and_then(Option::as_ref)
                    .map_or("?", nomus_core::Effect::name);
                format!("{} {fx}", t.name)
            },
        ),
    }
}

/// Screen position of `point` inside `rect`, for a clip `ticks` long.
fn point_pos(rect: Rect, ticks: u32, point: AutomationPoint) -> Pos2 {
    pos2(
        rect.left() + rect.width() * point.tick as f32 / ticks.max(1) as f32,
        rect.bottom() - rect.height() * point.normalized(),
    )
}

/// Draws the curve of `points` into `rect` (a clip `ticks` long): ramps between points,
/// held after the last one.
pub(super) fn paint_curve(
    painter: &egui::Painter,
    rect: Rect,
    ticks: u32,
    points: &[AutomationPoint],
    color: Color32,
) {
    let inside: Vec<Pos2> = points
        .iter()
        .filter(|p| p.tick < ticks)
        .map(|&p| point_pos(rect, ticks, p))
        .collect();
    let Some(&last) = inside.last() else {
        return;
    };
    let mut line = vec![pos2(rect.left(), inside[0].y)];
    line.extend(&inside);
    line.push(pos2(rect.right(), last.y));
    painter.add(egui::Shape::line(line, Stroke::new(1.5, color)));
}

impl Shell {
    /// Adds an automation clip for `target` at the loop start (or the song start) on the
    /// first free Playlist track, flat at the parameter's current value, and opens it.
    pub(super) fn add_automation_clip(&mut self, target: AutomationTarget) {
        let current = match target {
            AutomationTarget::ChannelVolume(id) => self.project.channel(id).map(|c| c.volume),
            AutomationTarget::ChannelPan(id) => self.project.channel(id).map(|c| c.pan),
            AutomationTarget::MixerVolume(t) => self.project.mixer.track(t).map(|m| m.volume),
            AutomationTarget::PluginParam { .. } => None,
        }
        .unwrap_or(1.0);
        self.add_automation_clip_at(target, target.normalize(current));
    }

    /// Like [`Shell::add_automation_clip`], flat at the normalized value `value`.
    pub(super) fn add_automation_clip_at(&mut self, target: AutomationTarget, value: f32) {
        let bar = self.project.time_signature.steps_per_bar();
        let start = self.project.playlist.loop_region.map_or(0, |(a, _)| a);
        let length = bar * 4;
        let end = start + length;
        let clips = &self.project.playlist.clips;
        let track = (0..PLAYLIST_TRACKS)
            .find(|t| {
                !clips
                    .iter()
                    .any(|c| c.track == *t && c.start < end && c.end() > start)
            })
            .unwrap_or(PLAYLIST_TRACKS - 1);
        let value = (value.clamp(0.0, 1.0) * f32::from(AUTOMATION_MAX)).round() as u16;
        let mut out = clips.clone();
        out.push(Clip {
            track,
            start,
            length,
            source: ClipSource::Automation {
                target,
                points: vec![AutomationPoint { tick: 0, value }],
            },
            ..Default::default()
        });
        self.edit(Command::SetClips(out));
        self.automation.editing = Some((track, start));
        self.notify(
            crate::i18n::tr_with(
                "Automation clip for {} added to the Playlist",
                &[&self.automation_name(target)],
            ),
            false,
        );
    }

    /// Human name of an automation target, with plugin parameter names when known.
    pub(super) fn automation_name(&self, target: AutomationTarget) -> String {
        if let AutomationTarget::PluginParam { owner, param } = target
            && let Some(name) = self.plugins.param_names.get(&(owner, param))
        {
            return format!("{} · {name}", owner_name(&self.project, owner));
        }
        target_name(&self.project, target)
    }

    /// Opens the point editor for the automation clip at `(track, start)`.
    pub(super) fn edit_automation_clip(&mut self, track: u16, start: u32) {
        self.automation.editing = Some((track, start));
        self.automation.drag = None;
    }

    fn set_points(
        &mut self,
        index: usize,
        points: Vec<AutomationPoint>,
        commit_from: Option<Vec<AutomationPoint>>,
    ) {
        let mut clips = self.project.playlist.clips.clone();
        let Some(ClipSource::Automation { points: p, .. }) =
            clips.get_mut(index).map(|c| &mut c.source)
        else {
            return;
        };
        match commit_from {
            None => {
                *p = points;
                let _ = Command::SetClips(clips).apply(&mut self.project);
                self.plan_dirty = true;
            }
            Some(from) => {
                // Restore the pre-gesture points, then apply the result as one undo step.
                *p = from;
                let _ = Command::SetClips(clips.clone()).apply(&mut self.project);
                if let Some(ClipSource::Automation { points: p, .. }) =
                    clips.get_mut(index).map(|c| &mut c.source)
                {
                    *p = points;
                }
                self.edit(Command::SetClips(clips));
            }
        }
    }

    /// The point editor window: click to add a point, drag to move it, right-click to
    /// delete it.
    pub(super) fn automation_window(&mut self, ui: &mut Ui) {
        let Some((track, start)) = self.automation.editing else {
            return;
        };
        let found = self
            .project
            .playlist
            .clips
            .iter()
            .enumerate()
            .find(|(_, c)| c.track == track && c.start == start)
            .and_then(|(i, c)| match &c.source {
                ClipSource::Automation { target, points } => {
                    Some((i, *target, points.clone(), c.length))
                }
                _ => None,
            });
        let Some((index, target, points, length)) = found else {
            self.automation.editing = None;
            return;
        };
        let p = self.palette;
        let title = self.automation_name(target);
        let mut open = true;
        let mut result: Option<CurveEdit> = None;
        let drag = &mut self.automation.drag;
        egui::Window::new(format!("{title} — automation"))
            .id(egui::Id::unique(("automation", track, start)))
            .open(&mut open)
            .collapsible(false)
            .default_width(520.0)
            .default_pos(ui.ctx().content_rect().center() - vec2(260.0, 120.0))
            .show(ui.ctx(), |ui| {
                ui.label(
                    RichText::new(crate::i18n::tr(
                        "Click to add a point · drag to move · right-click to delete",
                    ))
                    .color(p.text_muted)
                    .size(11.0),
                );
                result = curve_editor(ui, &p, target, &points, length, drag);
            });
        if let Some((pts, from)) = result {
            self.set_points(index, pts, from);
        }
        if !open {
            self.automation.editing = None;
            self.automation.drag = None;
        }
    }
}

/// A gesture's outcome: the new points, plus the points before the gesture when it
/// should be committed as one undo step (`None` = preview only).
type CurveEdit = (Vec<AutomationPoint>, Option<Vec<AutomationPoint>>);

/// The curve canvas of the automation editor.
fn curve_editor(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    target: AutomationTarget,
    points: &[AutomationPoint],
    length: u32,
    drag: &mut Option<(Vec<AutomationPoint>, usize)>,
) -> Option<CurveEdit> {
    let ticks = length * TICKS_PER_STEP;
    let mut result = None;
    let size = vec2(ui.available_width().max(320.0), 160.0);
    let (resp, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let rect = resp.rect.shrink(HANDLE);
    painter.rect_filled(resp.rect, CornerRadius::same(4), p.bg_raised);
    // Step grid: beats.
    for beat in 0..=length / 4 {
        let x = rect.left() + rect.width() * (beat * 4) as f32 / length.max(1) as f32;
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, p.text_muted.gamma_multiply(0.15)),
        );
    }
    paint_curve(&painter, rect, ticks, points, p.accent_pulse);
    for &pt in points.iter().filter(|pt| pt.tick < ticks) {
        painter.circle_filled(point_pos(rect, ticks, pt), HANDLE - 1.0, p.accent_pulse);
    }
    let to_point = |q: Pos2| {
        let fx = ((q.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let fy = ((rect.bottom() - q.y) / rect.height()).clamp(0.0, 1.0);
        let step = TICKS_PER_STEP / 4; // snap to 1/64 notes
        let tick = ((fx * ticks as f32) as u32 / step * step).min(ticks - 1);
        AutomationPoint {
            tick,
            value: (fy * f32::from(AUTOMATION_MAX)).round() as u16,
        }
    };
    let near = |q: Pos2| {
        points
            .iter()
            .position(|&pt| point_pos(rect, ticks, pt).distance(q) <= HANDLE * 2.0)
    };
    if let Some(q) = resp.hover_pos() {
        let v = target.value(to_point(q).normalized());
        let text = match target {
            AutomationTarget::ChannelPan(_) => format!("{:+.0}", v * 100.0),
            _ => format!("{:.0}%", v * 100.0),
        };
        painter.text(
            resp.rect.right_top() + vec2(-6.0, 4.0),
            Align2::RIGHT_TOP,
            text,
            FontId::monospace(11.0),
            p.text_muted,
        );
    }
    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(q) = ui.input(|i| i.pointer.press_origin())
    {
        let mut pts = points.to_vec();
        let i = near(q).unwrap_or_else(|| {
            pts.push(to_point(q));
            pts.len() - 1
        });
        *drag = Some((points.to_vec(), i));
        if pts.len() != points.len() {
            result = Some((pts, None));
        }
    }
    if let (Some((from, i)), Some(q)) = (drag.as_ref(), resp.interact_pointer_pos()) {
        let mut pts = if from.len() > points.len() {
            from.clone()
        } else {
            points.to_vec()
        };
        if pts.len() <= *i {
            pts.push(to_point(q));
        }
        pts[*i] = to_point(q);
        result = Some((pts, None));
    }
    if resp.drag_stopped()
        && let Some((from, _)) = drag.take()
    {
        let mut pts = points.to_vec();
        normalize_points(&mut pts);
        result = Some((pts, Some(from)));
    } else if resp.clicked()
        && let Some(q) = resp.interact_pointer_pos()
        && near(q).is_none()
    {
        let mut pts = points.to_vec();
        pts.push(to_point(q));
        normalize_points(&mut pts);
        result = Some((pts, Some(points.to_vec())));
    }
    if resp.secondary_clicked()
        && let Some(q) = resp.interact_pointer_pos()
        && let Some(i) = near(q)
    {
        let mut pts = points.to_vec();
        pts.remove(i);
        result = Some((pts, Some(points.to_vec())));
    }
    result
}
