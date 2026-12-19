//! The Mixer: master and insert strips with volume, pan, mute/solo, peak meters and four
//! effect slots, sends to buses, plus the effect editor window (with compressor
//! sidechain) and channel routing.

use egui::{CornerRadius, Rect, RichText, Sense, Ui, pos2, vec2};
use nomus_core::{ChannelId, Command, Effect, MAX_SENDS, MIXER_INSERTS, MixerTrack, TrackSend};

use super::Shell;
use crate::theme::Palette;
use crate::widgets::{self, KnobEdit};

const STRIP_W: f32 = 86.0;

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

/// Vertical stereo peak meter.
fn vmeter(ui: &mut Ui, p: &Palette, levels: [f32; 2], size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let w = (rect.width() - 2.0) / 2.0;
    for (i, level) in levels.into_iter().enumerate() {
        let x = rect.left() + i as f32 * (w + 2.0);
        let bar = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(1), p.bg_raised);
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

impl Shell {
    fn apply_track_change(&mut self, index: u8, change: TrackChange) {
        let set = |track| Command::SetMixerTrack { index, track };
        match change {
            TrackChange::Preview(t) => {
                let _ = set(*t).apply(&mut self.project);
                self.plan_dirty = true;
            }
            TrackChange::Commit { from, to } => {
                let _ = set(*from).apply(&mut self.project);
                self.edit(set(*to));
            }
            TrackChange::None => {}
        }
    }

    /// Channel-rack context menu entries that route `channel` to a mixer track.
    pub(super) fn route_menu(ui: &mut Ui, current: u8, channel: ChannelId) -> Option<Command> {
        let mut out = None;
        ui.menu_button(format!("Route to: {}", route_label(current)), |ui| {
            for i in 0..=MIXER_INSERTS {
                if ui.selectable_label(i == current, route_label(i)).clicked() {
                    out = Some(Command::SetChannelInsert { channel, insert: i });
                    ui.close();
                }
            }
        });
        out
    }

    /// The Mixer tab.
    pub(super) fn mixer(&mut self, ui: &mut Ui) {
        self.input_picker(ui);
        ui.add_space(6.0);
        egui::ScrollArea::both()
            .id_salt("mixer")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for index in 0..=MIXER_INSERTS {
                        self.strip(ui, index);
                        if index == 0 {
                            ui.add_space(10.0);
                        }
                    }
                });
            });
    }

    #[allow(clippy::too_many_lines)] // one strip: header, meter, knobs, buttons, slots
    fn strip(&mut self, ui: &mut Ui, index: u8) {
        let p = self.palette;
        let Some(track) = self.project.mixer.track(index).cloned() else {
            return;
        };
        let feeding = self
            .project
            .channels
            .iter()
            .filter(|c| c.insert == index)
            .count();
        let mut change = TrackChange::None;
        let mut slot_action: Option<(usize, Option<Option<Effect>>)> = None;
        let plugins_available = self.plugins_available();
        let effect_plugins = self.effect_listings();
        let mut scan = false;
        let mut ceiling_edit = KnobEdit::None;
        let stroke = if index == 0 {
            egui::Stroke::new(1.0, p.accent_pulse.gamma_multiply(0.5))
        } else {
            egui::Stroke::NONE
        };
        egui::Frame::new()
            .fill(p.bg_base)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.set_width(STRIP_W);
                ui.vertical_centered(|ui| {
                    let title = RichText::new(&track.name).size(11.0).strong();
                    ui.label(if index == 0 {
                        title.color(p.accent_pulse)
                    } else {
                        title.color(p.text_primary)
                    });
                    ui.label(
                        RichText::new(if index == 0 {
                            "MASTER".to_owned()
                        } else {
                            format!("{feeding} ch")
                        })
                        .size(9.5)
                        .color(p.text_muted),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        vmeter(
                            ui,
                            &p,
                            self.track_meters[usize::from(index)],
                            vec2(14.0, 110.0),
                        );
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            let (r, e) = widgets::knob(ui, &p, track.volume, 0.0..=1.25, 1.0, 30.0);
                            r.on_hover_text(format!(
                                "Volume {:.1} dB",
                                20.0 * track.volume.max(1e-6).log10()
                            ));
                            ui.label(RichText::new("VOL").size(9.0).color(p.text_muted));
                            if !matches!(e, KnobEdit::None) {
                                change = TrackChange::from_knob(e, &track, |t, v| t.volume = v);
                            }
                            let pan01 = (track.pan + 1.0) * 0.5;
                            let (r, e) = widgets::knob(ui, &p, pan01, 0.0..=1.0, 0.5, 26.0);
                            r.on_hover_text(format!("Pan {:+.0}", track.pan * 100.0));
                            ui.label(RichText::new("PAN").size(9.0).color(p.text_muted));
                            if !matches!(e, KnobEdit::None) {
                                change =
                                    TrackChange::from_knob(e, &track, |t, v| t.pan = v * 2.0 - 1.0);
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if widgets::led(ui, track.mute, p.state_warn, &p, 16.0)
                            .on_hover_text(crate::i18n::tr("Mute"))
                            .clicked()
                        {
                            let mut t = Box::new(track.clone());
                            t.mute = !t.mute;
                            change = TrackChange::Commit {
                                from: Box::new(track.clone()),
                                to: t,
                            };
                        }
                        ui.label(RichText::new("M").size(9.0).color(p.text_muted));
                        if index > 0 {
                            if widgets::led(ui, track.solo, p.accent_pulse, &p, 16.0)
                                .on_hover_text(crate::i18n::tr("Solo"))
                                .clicked()
                            {
                                let mut t = Box::new(track.clone());
                                t.solo = !t.solo;
                                change = TrackChange::Commit {
                                    from: Box::new(track.clone()),
                                    to: t,
                                };
                            }
                            ui.label(RichText::new("S").size(9.0).color(p.text_muted));
                        }
                    });
                    ui.add_space(4.0);
                    for (slot, effect) in track.effects.iter().enumerate() {
                        let label = effect.as_ref().map_or("—", Effect::name);
                        let color = if effect.is_some() {
                            p.text_primary
                        } else {
                            p.text_muted
                        };
                        let b = egui::Button::new(RichText::new(label).size(10.5).color(color))
                            .truncate()
                            .fill(p.bg_surface);
                        let r = ui
                            .add_sized(vec2(STRIP_W - 4.0, 20.0), b)
                            .on_hover_text(format!("{label}\nClick: edit · right-click: change"));
                        if r.clicked() {
                            if effect.is_some() {
                                self.fx_editing = Some((index, slot));
                            } else {
                                slot_action = Some((slot, Some(Some(Effect::DEFAULTS[0].clone()))));
                            }
                        }
                        r.context_menu(|ui| {
                            for d in Effect::DEFAULTS {
                                if ui.button(d.name()).clicked() {
                                    slot_action = Some((slot, Some(Some(d))));
                                    ui.close();
                                }
                            }
                            if plugins_available {
                                ui.menu_button("Plugins", |ui| match &effect_plugins {
                                    None => {
                                        if ui.button(crate::i18n::tr("Scan for plugins")).clicked()
                                        {
                                            scan = true;
                                            ui.close();
                                        }
                                    }
                                    Some(list) if list.is_empty() => {
                                        ui.label(
                                            RichText::new(crate::i18n::tr(
                                                "No effect plugins found.",
                                            ))
                                            .color(p.text_muted),
                                        );
                                    }
                                    Some(list) => {
                                        for l in list {
                                            if ui.button(&l.name).clicked() {
                                                slot_action = Some((
                                                    slot,
                                                    Some(Some(Effect::Plugin {
                                                        id: l.id.clone(),
                                                        name: l.name.clone(),
                                                        state: None,
                                                    })),
                                                ));
                                                ui.close();
                                            }
                                        }
                                    }
                                });
                            }
                            if effect.is_some() && ui.button("Remove").clicked() {
                                slot_action = Some((slot, Some(None)));
                                ui.close();
                            }
                        });
                    }
                    if index > 0 {
                        let c = send_controls(ui, &p, index, &track);
                        if !matches!(c, TrackChange::None) {
                            change = c;
                        }
                    }
                    if index == 0 {
                        ui.add_space(4.0);
                        let c = self.project.mixer.limiter_ceiling_db;
                        let (r, e) = widgets::knob(ui, &p, c, -12.0..=0.0, -0.3, 26.0);
                        r.on_hover_text(format!("Limiter ceiling {c:.1} dBFS"));
                        ui.label(RichText::new("LIMIT").size(9.0).color(p.text_muted));
                        ceiling_edit = e;
                    }
                });
            });
        self.apply_track_change(index, change);
        if scan {
            self.scan_plugins();
        }
        if let Some((slot, Some(effect))) = slot_action
            && let Some(mut t) = self.project.mixer.track(index).cloned()
        {
            let open = effect.is_some();
            t.effects[slot] = effect;
            self.edit(Command::SetMixerTrack { index, track: t });
            if open {
                self.fx_editing = Some((index, slot));
            }
        }
        match ceiling_edit {
            KnobEdit::Preview(v) => {
                let _ = Command::SetLimiterCeiling(v).apply(&mut self.project);
                self.plan_dirty = true;
            }
            KnobEdit::Commit { from, to } => {
                let _ = Command::SetLimiterCeiling(from).apply(&mut self.project);
                self.edit(Command::SetLimiterCeiling(to));
            }
            KnobEdit::None => {}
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
        let editor_title = format!("{} — {}", track.name, effect.name());
        egui::Window::new(format!(
            "{} — {} (slot {})",
            track.name,
            effect.name(),
            slot + 1
        ))
        .id(egui::Id::unique(("fx_editor", index, slot)))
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
                let c = sidechain_picker(ui, &p, index, slot, sidechain, &track);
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

/// The SENDS block of insert `index`: one level knob per send (right-click removes it)
/// and a menu that adds a send to a higher-numbered insert.
fn send_controls(ui: &mut Ui, p: &Palette, index: u8, track: &MixerTrack) -> TrackChange {
    let mut change = TrackChange::None;
    ui.add_space(4.0);
    ui.label(RichText::new("SENDS").size(9.0).color(p.text_muted));
    for (k, send) in track.sends.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let (r, e) = widgets::knob(ui, p, send.level, 0.0..=1.0, 0.5, 18.0);
            let r = r.on_hover_text(format!(
                "Send to {}: {:.0}%\nRight-click: remove",
                route_label(send.to),
                send.level * 100.0
            ));
            if !matches!(e, KnobEdit::None) {
                change = TrackChange::from_knob(e, track, |t, v| t.sends[k].level = v);
            }
            r.context_menu(|ui| {
                if ui.button(crate::i18n::tr("Remove send")).clicked() {
                    change = TrackChange::commit(track, |t| {
                        t.sends.remove(k);
                    });
                    ui.close();
                }
            });
            ui.label(
                RichText::new(format!("Ins {}", send.to))
                    .size(10.0)
                    .monospace()
                    .color(p.text_primary),
            );
        });
    }
    let free: Vec<u8> = (index + 1..=MIXER_INSERTS)
        .filter(|to| !track.sends.iter().any(|s| s.to == *to))
        .collect();
    if track.sends.len() < MAX_SENDS && !free.is_empty() {
        ui.menu_button(RichText::new("+ Send").size(10.0), |ui| {
            for to in free {
                if ui.button(route_label(to)).clicked() {
                    change = TrackChange::commit(track, |t| {
                        t.sends.push(TrackSend { to, level: 0.5 });
                    });
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(crate::i18n::tr(
            "Send this insert to a bus (a higher-numbered insert)",
        ));
    }
    change
}

/// Sidechain source picker for the compressor in `slot` of insert `index`: off or any
/// lower-numbered insert.
fn sidechain_picker(
    ui: &mut Ui,
    p: &Palette,
    index: u8,
    slot: usize,
    current: Option<u8>,
    track: &MixerTrack,
) -> TrackChange {
    let mut change = TrackChange::None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("SIDECHAIN").size(9.5).color(p.text_muted));
        let mut chosen = current;
        egui::ComboBox::from_id_salt(("sidechain", index, slot))
            .selected_text(current.map_or_else(|| "Off".to_owned(), route_label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, "Off");
                for k in 1..index {
                    ui.selectable_value(&mut chosen, Some(k), route_label(k));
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

/// "Master" or "Insert N".
pub(super) fn route_label(index: u8) -> String {
    if index == 0 {
        "Master".to_owned()
    } else {
        format!("Insert {index}")
    }
}
