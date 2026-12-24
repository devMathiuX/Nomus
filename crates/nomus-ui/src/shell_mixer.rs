//! The Mixer: master and insert strips (colour, volume, pan, mute/solo, peak meters),
//! the effect editor window (with compressor sidechain) and channel routing. The effect
//! chain of the selected strip is in [`rack`].

use egui::{
    Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use nomus_core::{ChannelId, Color, Command, Effect, MIXER_INSERTS, MixerTrack, Project};

use super::Shell;
use super::plugins::PluginListing;
use crate::i18n::tr;
use crate::theme::{Palette, contrast_ratio};
use crate::widgets::{self, KnobEdit};

#[path = "shell_mixer_rack.rs"]
mod rack;

const STRIP_W: f32 = 66.0;
/// Shortest strip that still shows every control; a lower view scrolls.
const STRIP_MIN_H: f32 = 190.0;
/// Width of the effect rack.
const RACK_W: f32 = 270.0;

/// Track colours offered in the menus: distinct hues that read on both themes.
const SWATCHES: [Color; 12] = [
    Color(0xE5, 0x48, 0x4D),
    Color(0xF7, 0x7F, 0x3A),
    Color(0xF2, 0xB8, 0x3B),
    Color(0xA3, 0xC9, 0x3A),
    Color(0x3F, 0xB9, 0x68),
    Color(0x2B, 0xB8, 0xA6),
    Color(0x3A, 0xA8, 0xE8),
    Color(0x4B, 0x78, 0xF0),
    Color::VIOLET,
    Color(0xB0, 0x5C, 0xE0),
    Color(0xE8, 0x60, 0xB0),
    Color(0x9A, 0xA2, 0xB4),
];

/// Mixer view state.
#[derive(Debug)]
pub(super) struct MixerState {
    /// Track whose chain the effect rack shows (`0` = master).
    pub(super) selected: u8,
    /// Name being typed in the rack.
    name: Option<String>,
    /// Put the keyboard in the name field on the next frame.
    focus_name: bool,
    /// Text typed in the effect picker.
    search: String,
    /// Effect whose editor opens once its plugin is running.
    open: Option<(u8, usize)>,
}

impl Default for MixerState {
    fn default() -> Self {
        Self {
            selected: 1,
            name: None,
            focus_name: false,
            search: String::new(),
            open: None,
        }
    }
}

/// A track edit produced by a strip this frame.
enum TrackChange {
    None,
    Preview(Box<MixerTrack>),
    Commit {
        from: Box<MixerTrack>,
        to: Box<MixerTrack>,
    },
}

impl TrackChange {
    /// A one-step edit from `track` to `track` changed by `f`.
    fn commit(track: &MixerTrack, f: impl FnOnce(&mut MixerTrack)) -> Self {
        let mut to = Box::new(track.clone());
        f(&mut to);
        Self::Commit {
            from: Box::new(track.clone()),
            to,
        }
    }

    fn from_knob(edit: KnobEdit, track: &MixerTrack, set: impl Fn(&mut MixerTrack, f32)) -> Self {
        let with = |v: f32| {
            let mut t = Box::new(track.clone());
            set(&mut t, v);
            t
        };
        match edit {
            KnobEdit::None => Self::None,
            KnobEdit::Preview(v) => Self::Preview(with(v)),
            KnobEdit::Commit { from, to } => Self::Commit {
                from: with(from),
                to: with(to),
            },
        }
    }
}

/// Getter and setter of one effect field.
type Accessors = (fn(&Effect) -> f32, fn(&mut Effect, f32));

/// One knob of an effect editor.
struct FxParam {
    label: &'static str,
    lo: f32,
    hi: f32,
    get: fn(&Effect) -> f32,
    set: fn(&mut Effect, f32),
    display: fn(f32) -> String,
}

fn db(v: f32) -> String {
    format!("{v:+.1} dB")
}
fn pct(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}
fn ms(v: f32) -> String {
    format!("{:.0} ms", v * 1000.0)
}

macro_rules! field {
    ($variant:ident, $f:ident) => {
        (
            |e: &Effect| match *e {
                Effect::$variant { $f, .. } => $f,
                _ => 0.0,
            },
            |e: &mut Effect, v: f32| {
                if let Effect::$variant { $f, .. } = e {
                    *$f = v;
                }
            },
        )
    };
}

fn params_for(e: &Effect) -> Vec<FxParam> {
    let p = |label, lo, hi, (get, set): Accessors, display| FxParam {
        label,
        lo,
        hi,
        get,
        set,
        display,
    };
    match e {
        Effect::Eq3 { .. } => vec![
            p("LOW", -18.0, 18.0, field!(Eq3, low_db), db),
            p("MID", -18.0, 18.0, field!(Eq3, mid_db), db),
            p("HIGH", -18.0, 18.0, field!(Eq3, high_db), db),
        ],
        Effect::Compressor { .. } => vec![
            p("THRESH", -60.0, 0.0, field!(Compressor, threshold_db), db),
            p("RATIO", 1.0, 20.0, field!(Compressor, ratio), |v| {
                format!("{v:.1}:1")
            }),
            p("ATTACK", 0.0001, 0.2, field!(Compressor, attack), ms),
            p("RELEASE", 0.005, 1.5, field!(Compressor, release), ms),
            p("MAKEUP", 0.0, 24.0, field!(Compressor, makeup_db), db),
        ],
        Effect::Delay { .. } => vec![
            p("TIME", 0.0625, 2.0, field!(Delay, beats), |v| {
                format!("{v:.2} beats")
            }),
            p("FEEDBACK", 0.0, 0.95, field!(Delay, feedback), pct),
            p("MIX", 0.0, 1.0, field!(Delay, mix), pct),
        ],
        Effect::Reverb { .. } => vec![
            p("SIZE", 0.0, 1.0, field!(Reverb, size), pct),
            p("DAMP", 0.0, 1.0, field!(Reverb, damping), pct),
            p("MIX", 0.0, 1.0, field!(Reverb, mix), pct),
        ],
        Effect::Plugin { .. } => Vec::new(),
    }
}

fn default_of(e: &Effect) -> Effect {
    Effect::DEFAULTS
        .into_iter()
        .find(|d| std::mem::discriminant(d) == std::mem::discriminant(e))
        .unwrap_or_else(|| e.clone())
}

/// Draws `add` at `rect` without moving the layout of `ui`.
fn place<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    add(&mut ui.new_child(UiBuilder::new().max_rect(rect)))
}

/// `volume` (linear) in decibels.
fn volume_db(volume: f32) -> String {
    if volume <= 0.0 {
        "-∞ dB".to_owned()
    } else {
        format!("{:+.1} dB", 20.0 * volume.log10())
    }
}

/// Vertical stereo peak meter filling `rect`.
fn paint_meter(ui: &Ui, p: &Palette, levels: [f32; 2], rect: Rect) {
    let w = (rect.width() - 2.0) / 2.0;
    for (i, level) in levels.into_iter().enumerate() {
        let x = rect.left() + i as f32 * (w + 2.0);
        let bar = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), p.bg_deep);
        let dbv = 20.0 * level.max(1e-6).log10();
        let t = ((dbv + 48.0) / 48.0).clamp(0.0, 1.0);
        let color = if level >= 0.99 {
            p.state_clip
        } else if dbv > -6.0 {
            p.state_warn
        } else {
            p.accent_pulse
        };
        if t > 0.0 {
            let h = bar.height() * t;
            let fill = Rect::from_min_max(pos2(bar.left(), bar.bottom() - h), bar.max);
            ui.painter().rect_filled(fill, CornerRadius::same(1), color);
        }
    }
}

/// Name of mixer track `index`: "Master", "Insert 3", or "3 · Voice" once renamed.
pub(super) fn insert_name(project: &Project, index: u8) -> String {
    let default = route_label(index);
    match project.mixer.track(index) {
        Some(t) if index > 0 && t.name != default && !t.name.is_empty() => {
            format!("{index} · {}", t.name)
        }
        _ => default,
    }
}

/// `c` as an egui colour.
pub(super) fn color32(c: Color) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// Black or white, whichever reads better on `fill`.
fn text_on(fill: Color32) -> Color32 {
    if contrast_ratio(Color32::BLACK, fill) >= contrast_ratio(Color32::WHITE, fill) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// Colour swatches with a "no colour" choice. Returns whether `color` was picked anew.
pub(super) fn color_swatches(ui: &mut Ui, p: &Palette, color: &mut Option<Color>) -> bool {
    let current = *color;
    let mut picked = false;
    ui.label(RichText::new(tr("COLOUR")).size(10.0).color(p.text_muted));
    egui::Grid::new("swatches")
        .min_col_width(0.0)
        .spacing(vec2(6.0, 6.0))
        .show(ui, |ui| {
            for (i, c) in SWATCHES.into_iter().enumerate() {
                let (rect, r) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(4), color32(c));
                if current == Some(c) || r.hovered() {
                    ui.painter().rect_stroke(
                        rect.expand(2.0),
                        CornerRadius::same(5),
                        Stroke::new(1.5, p.text_primary),
                        egui::StrokeKind::Outside,
                    );
                }
                if r.clicked() {
                    *color = Some(c);
                    picked = true;
                }
                if i % 6 == 5 {
                    ui.end_row();
                }
            }
        });
    if current.is_some() && ui.button(tr("No colour")).clicked() {
        *color = None;
        picked = true;
    }
    picked
}

impl Shell {
    fn apply_track_change(&mut self, index: u8, change: TrackChange) {
        let set = |track| Command::SetMixerTrack { index, track };
        match change {
            TrackChange::Preview(t) => {
                let _ = set(t).apply(&mut self.project);
                self.plan_dirty = true;
            }
            TrackChange::Commit { from, to } => {
                let _ = set(from).apply(&mut self.project);
                self.edit(set(to));
            }
            TrackChange::None => {}
        }
    }

    /// One undoable edit of mixer track `index`.
    pub(super) fn edit_track(&mut self, index: u8, f: impl FnOnce(&mut MixerTrack)) {
        if let Some(mut track) = self.project.mixer.track(index).cloned() {
            f(&mut track);
            let track = Box::new(track);
            self.edit(Command::SetMixerTrack { index, track });
        }
    }

    /// Channel-rack context menu entries that route `channel` to a mixer track.
    pub(super) fn route_menu(
        ui: &mut Ui,
        project: &Project,
        current: u8,
        channel: ChannelId,
    ) -> Option<Command> {
        let mut out = None;
        ui.menu_button(
            format!("{}: {}", tr("Route to"), insert_name(project, current)),
            |ui| {
                if let Some(insert) = insert_choices(ui, project, current) {
                    out = Some(Command::SetChannelInsert { channel, insert });
                }
            },
        );
        out
    }

    /// The Mixer tab: the strips, and the selected track's effect chain on the right.
    pub(super) fn mixer(&mut self, ui: &mut Ui) {
        self.input_picker(ui);
        ui.add_space(6.0);
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        let split = (area.right() - RACK_W).max(area.left() + STRIP_W * 2.0);
        let strips = Rect::from_min_max(area.min, pos2(split - 10.0, area.bottom()));
        let rack = Rect::from_min_max(pos2(split, area.top()), area.max);

        place(ui, strips, |ui| {
            egui::ScrollArea::both()
                .id_salt("mixer")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Room for the horizontal scroll bar.
                    let height = (strips.height() - 12.0).max(STRIP_MIN_H);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for index in 0..=MIXER_INSERTS {
                            self.strip(ui, index, height);
                            if index == 0 {
                                ui.add_space(8.0);
                            }
                        }
                    });
                });
        });
        place(ui, rack, |ui| {
            egui::Frame::new()
                .fill(self.palette.bg_base)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("effect_rack")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.effect_rack(ui));
                });
        });
        self.dragged_label(ui);
    }

    /// One mixer strip: name and colour, pan, meter with fader, switches. Clicking
    /// anywhere on it selects the track.
    #[allow(clippy::too_many_lines)] // one strip, top to bottom
    fn strip(&mut self, ui: &mut Ui, index: u8, height: f32) {
        let p = self.palette;
        let Some(track) = self.project.mixer.track(index).cloned() else {
            return;
        };
        let selected = self.mixer.selected == index;
        let (rect, bg) = ui.allocate_exact_size(vec2(STRIP_W, height), Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        // Grabbing one of its controls selects the strip too.
        if ui.input(|i| i.pointer.any_pressed()) && bg.contains_pointer() {
            self.select_insert(index);
        }
        let radius = CornerRadius::same(5);
        let color = track.color.map(color32);
        let fill = if selected { p.bg_raised } else { p.bg_base };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        if let Some(c) = color {
            painter.rect_filled(rect, radius, c.gamma_multiply(0.10));
        }
        let header = Rect::from_min_size(rect.min, vec2(STRIP_W, 22.0));
        let header_fill = color.unwrap_or(p.line_subtle);
        painter.rect_filled(
            header,
            CornerRadius {
                nw: 5,
                ne: 5,
                sw: 0,
                se: 0,
            },
            header_fill,
        );
        let name = if index > 0 && track.name == route_label(index) {
            format!("{} {index}", tr("Ins"))
        } else {
            track.name.clone()
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            name,
            FontId::proportional(11.0),
            if color.is_some() {
                text_on(header_fill)
            } else {
                p.text_primary
            },
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(STRIP_W - 8.0);
        let galley = painter.layout_job(job);
        painter.galley(
            header.center() - galley.size() * 0.5,
            galley,
            p.text_primary,
        );
        painter.text(
            pos2(rect.center().x, header.bottom() + 9.0),
            Align2::CENTER_CENTER,
            if index == 0 {
                "M".to_owned()
            } else {
                index.to_string()
            },
            FontId::monospace(10.0),
            if selected {
                p.text_primary
            } else {
                p.text_muted
            },
        );

        let mut change = TrackChange::None;
        let pan_y = header.bottom() + 18.0;
        let pan_rect =
            Rect::from_center_size(pos2(rect.center().x, pan_y + 12.0), vec2(24.0, 24.0));
        place(ui, pan_rect, |ui| {
            let (r, e) = widgets::knob(ui, &p, (track.pan + 1.0) * 0.5, 0.0..=1.0, 0.5, 24.0);
            r.on_hover_text(format!("{} {:+.0}", tr("Pan"), track.pan * 100.0));
            if !matches!(e, KnobEdit::None) {
                change = TrackChange::from_knob(e, &track, |t, v| t.pan = v * 2.0 - 1.0);
            }
        });

        let bottom = rect.bottom() - 6.0;
        let switches = Rect::from_min_max(
            pos2(rect.left() + 5.0, bottom - 18.0),
            pos2(rect.right() - 5.0, bottom),
        );
        let level = Rect::from_min_max(
            pos2(rect.left(), pan_rect.bottom() + 8.0),
            pos2(rect.right(), switches.top() - 18.0),
        );
        let cx = rect.center().x;
        let meter =
            Rect::from_min_max(pos2(cx - 20.0, level.top()), pos2(cx - 8.0, level.bottom()));
        let fader =
            Rect::from_min_max(pos2(cx - 3.0, level.top()), pos2(cx + 23.0, level.bottom()));
        paint_meter(ui, &p, self.track_meters[usize::from(index)], meter);
        place(ui, fader, |ui| {
            let cap = color.unwrap_or(p.text_muted);
            let (r, e) = widgets::fader(ui, &p, track.volume, 0.0..=1.25, 1.0, fader.size(), cap);
            r.on_hover_text(format!("{} {}", tr("Volume"), volume_db(track.volume)));
            if !matches!(e, KnobEdit::None) {
                change = TrackChange::from_knob(e, &track, |t, v| t.volume = v);
            }
        });
        ui.painter().text(
            pos2(cx, switches.top() - 8.0),
            Align2::CENTER_CENTER,
            volume_db(track.volume),
            FontId::monospace(9.0),
            p.text_muted,
        );

        place(ui, switches, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let size = vec2(17.0, 17.0);
                if widgets::chip(ui, &p, "M", track.mute, p.state_warn, size)
                    .on_hover_text(tr("Mute"))
                    .clicked()
                {
                    change = TrackChange::commit(&track, |t| t.mute = !t.mute);
                }
                if index > 0
                    && widgets::chip(ui, &p, "S", track.solo, p.state_play, size)
                        .on_hover_text(tr("Solo"))
                        .clicked()
                {
                    change = TrackChange::commit(&track, |t| t.solo = !t.solo);
                }
                let used = track.effects.iter().flatten().count();
                if used > 0
                    && widgets::chip(ui, &p, "FX", !track.fx_off, p.accent_pulse, size)
                        .on_hover_text(tr("Effects on or off for this track"))
                        .clicked()
                {
                    change = TrackChange::commit(&track, |t| t.fx_off = !t.fx_off);
                }
            });
        });

        // A plugin dragged from the browser goes to the end of this track's chain.
        let dragging = bg.dnd_hover_payload::<PluginListing>().is_some();
        if selected || dragging {
            ui.painter().rect_stroke(
                rect,
                radius,
                Stroke::new(1.5, p.accent_pulse),
                egui::StrokeKind::Inside,
            );
        }
        bg.context_menu(|ui| {
            let mut c = track.color;
            if color_swatches(ui, &p, &mut c) {
                change = TrackChange::commit(&track, |t| t.color = c);
                ui.close();
            }
            if index > 0 {
                ui.separator();
                if ui.button(tr("Rename")).clicked() {
                    self.mixer.focus_name = true;
                    ui.close();
                }
            }
        });
        if let Some(l) = bg.dnd_release_payload::<PluginListing>() {
            self.add_effect(index, l.as_effect());
        }
        self.apply_track_change(index, change);
    }

    /// Selects mixer track `index`: the effect rack shows its chain.
    pub(super) fn select_insert(&mut self, index: u8) {
        if self.mixer.selected != index {
            self.mixer.selected = index;
            self.mixer.name = None;
        }
    }

    /// Editor window for [`Shell::fx_editing`].
    pub(super) fn effect_window(&mut self, ui: &mut Ui) {
        let Some((index, slot)) = self.fx_editing else {
            return;
        };
        let Some(track) = self.project.mixer.track(index).cloned() else {
            self.fx_editing = None;
            return;
        };
        let Some(effect) = track.effects.get(slot).cloned().flatten() else {
            self.fx_editing = None;
            return;
        };
        let p = self.palette;
        let mut open = true;
        let mut change = TrackChange::None;
        let editor_title = format!("{} · {}", insert_name(&self.project, index), effect.name());
        egui::Window::new(&editor_title)
            .id(egui::Id::unique(("fx_editor", index, slot)))
            .default_pos(ui.ctx().content_rect().center() - vec2(160.0, 120.0))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                if effect.is_plugin() {
                    self.effect_editor_controls(ui, index, slot, &editor_title);
                    return;
                }
                ui.horizontal(|ui| {
                    for param in params_for(&effect) {
                        ui.vertical(|ui| {
                            ui.set_width(58.0);
                            let value = (param.get)(&effect);
                            let default = (param.get)(&default_of(&effect));
                            let (r, e) =
                                widgets::knob(ui, &p, value, param.lo..=param.hi, default, 32.0);
                            r.on_hover_text(format!(
                                "{}: {}  (double-click = default)",
                                param.label,
                                (param.display)(value)
                            ));
                            ui.label(RichText::new(param.label).size(9.5).color(p.text_muted));
                            ui.label(
                                RichText::new((param.display)(value))
                                    .size(9.5)
                                    .monospace()
                                    .color(p.text_primary),
                            );
                            if !matches!(e, KnobEdit::None) {
                                change = TrackChange::from_knob(e, &track, |t, v| {
                                    if let Some(fx) = t.effects[slot].as_mut() {
                                        (param.set)(fx, v);
                                    }
                                });
                            }
                        });
                    }
                });
                if let Effect::Compressor { sidechain, .. } = effect
                    && index > 1
                {
                    let c =
                        sidechain_picker(ui, &p, &self.project, (index, slot), sidechain, &track);
                    if !matches!(c, TrackChange::None) {
                        change = c;
                    }
                }
            });
        self.apply_track_change(index, change);
        if !open {
            self.fx_editing = None;
        }
    }
}

/// Sidechain source picker for the compressor in `slot` of insert `index`: off or any
/// lower-numbered insert.
fn sidechain_picker(
    ui: &mut Ui,
    p: &Palette,
    project: &Project,
    (index, slot): (u8, usize),
    current: Option<u8>,
    track: &MixerTrack,
) -> TrackChange {
    let mut change = TrackChange::None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("SIDECHAIN").size(9.5).color(p.text_muted));
        let mut chosen = current;
        egui::ComboBox::from_id_salt(("sidechain", index, slot))
            .selected_text(
                current.map_or_else(|| tr("Off").to_owned(), |k| insert_name(project, k)),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, tr("Off"));
                for k in 1..index {
                    ui.selectable_value(&mut chosen, Some(k), insert_name(project, k));
                }
            })
            .response
            .on_hover_text(
                "Duck this track by another insert's signal (taken after its effects, \
                 before its fader, so a muted key track still works)",
            );
        if chosen != current {
            change = TrackChange::commit(track, |t| {
                if let Some(Effect::Compressor { sidechain, .. }) = t.effects[slot].as_mut() {
                    *sidechain = chosen;
                }
            });
        }
    });
    change
}

/// Buttons for every mixer track; returns the one clicked.
pub(super) fn insert_choices(ui: &mut Ui, project: &Project, current: u8) -> Option<u8> {
    let mut out = None;
    for i in 0..=MIXER_INSERTS {
        if ui
            .selectable_label(i == current, insert_name(project, i))
            .clicked()
        {
            out = Some(i);
            ui.close();
        }
    }
    out
}

/// "Master" or "Insert N".
fn route_label(index: u8) -> String {
    if index == 0 {
        "Master".to_owned()
    } else {
        format!("Insert {index}")
    }
}
