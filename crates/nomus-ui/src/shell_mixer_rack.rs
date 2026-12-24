//! The effect rack beside the mixer strips: the selected track's name and colour, what
//! feeds it, its chain of effect slots, and its sends.

use egui::{
    Align2, CornerRadius, DragAndDrop, FontId, Popup, PopupCloseBehavior, Rect, RichText, Sense,
    Stroke, Ui, pos2, vec2,
};
use nomus_core::{
    Command, Effect, FX_SLOTS, MAX_SENDS, MIXER_INSERTS, MixerTrack, PLAYLIST_TRACKS, Project,
    TrackSend,
};

use super::super::Shell;
use super::super::plugins::{PluginListing, plugin_format};
use super::{TrackChange, color_swatches, color32, insert_name, place, route_label};
use crate::i18n::tr;
use crate::theme::Palette;
use crate::widgets::{self, Glyph, KnobEdit};

/// An effect being dragged within its chain: (mixer track, slot).
struct DraggedSlot(u8, usize);

/// What a slot's menu asked for.
enum SlotAction {
    /// Put this effect in the slot.
    Set(Effect),
    /// Move the effect to another slot.
    Move(usize),
    Remove,
    /// Open the effect's own editor.
    Open,
    /// Open the window with the plugin's automatable parameters.
    Parameters,
}

fn heading(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(10.0).color(p.text_muted));
}

/// Name of Playlist track `t`.
fn playlist_name(project: &Project, t: u16) -> String {
    let name = project.playlist.track(t).name;
    if name.is_empty() {
        format!("{} {}", tr("Track"), t + 1)
    } else {
        name
    }
}

impl PluginListing {
    /// The effect slot content that runs this plugin with its default settings.
    pub(in super::super) fn as_effect(&self) -> Effect {
        Effect::Plugin {
            id: self.id.clone(),
            name: self.name.clone(),
            state: None,
        }
    }
}

impl Shell {
    /// Puts `effect` in a slot and opens its editor, or empties the slot.
    pub(super) fn set_effect(&mut self, index: u8, slot: usize, effect: Option<Effect>) {
        // Undo brings a removed plugin back as it sounded, not as it was last saved.
        self.capture_plugin_states();
        let open = effect.is_some();
        self.edit_track(index, |t| t.set_effect(slot, effect));
        if open {
            self.mixer.open = Some((index, slot));
        } else if self.fx_editing == Some((index, slot)) {
            self.fx_editing = None;
        }
    }

    /// Adds `effect` to the end of mixer track `index`'s chain and shows it.
    pub(in super::super) fn add_effect(&mut self, index: u8, effect: Effect) {
        let Some(track) = self.project.mixer.track(index) else {
            return;
        };
        // After the last effect, or in a gap when the last slot is taken.
        let after = track
            .effects
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1);
        let slot = if after < FX_SLOTS {
            Some(after)
        } else {
            track.free_slot()
        };
        self.select_insert(index);
        if let Some(slot) = slot {
            self.set_effect(index, slot, Some(effect));
        } else {
            let name = insert_name(&self.project, index);
            self.notify(
                format!("{name}: {}", tr("all effect slots are in use")),
                true,
            );
        }
    }

    fn move_effect(&mut self, index: u8, from: usize, to: usize) {
        if from == to {
            return;
        }
        self.capture_plugin_states();
        self.edit(Command::MoveEffect {
            track: index,
            from: from as u8,
            to: to as u8,
        });
        // The open editor window belongs to a slot, not to the effect that left it.
        self.fx_editing = None;
    }

    /// Opens the editor asked for by the last click, now that its plugin is running.
    /// Call after the plugins were synced.
    pub(in super::super) fn open_pending_effect(&mut self) {
        let Some((index, slot)) = self.mixer.open.take() else {
            return;
        };
        let Some(track) = self.project.mixer.track(index) else {
            return;
        };
        let Some(Some(effect)) = track.effects.get(slot) else {
            return;
        };
        let title = format!("{} · {}", insert_name(&self.project, index), effect.name());
        if !(effect.is_plugin() && self.toggle_effect_editor(index, slot, &title)) {
            self.fx_editing = Some((index, slot));
        }
    }

    /// The effect picker: Nomus effects and every scanned effect plugin, with a search
    /// field. Returns the effect chosen this frame.
    fn effect_picker(&mut self, ui: &mut Ui) -> Option<Effect> {
        let p = self.palette;
        let mut picked = None;
        ui.set_width(250.0);
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.mixer.search)
                .hint_text(tr("Search effects and plugins"))
                .desired_width(f32::INFINITY),
        );
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        let query = self.mixer.search.trim().to_lowercase();
        let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let mut first = None;
        let plugins = self.effect_listings();
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                // Leaves the scroll bar its own column.
                ui.set_max_width(ui.available_width() - 10.0);
                if Effect::DEFAULTS.iter().any(|e| matches(e.name())) {
                    heading(ui, &p, "NOMUS");
                }
                for e in Effect::DEFAULTS.into_iter().filter(|e| matches(e.name())) {
                    let r = ui.add(
                        egui::Button::selectable(false, e.name())
                            .min_size(vec2(ui.available_width(), 0.0)),
                    );
                    if r.clicked() {
                        picked = Some(e.clone());
                    }
                    first.get_or_insert(e);
                }
                if !self.plugins_available() {
                    return;
                }
                ui.add_space(4.0);
                heading(ui, &p, tr("PLUGINS"));
                let list = plugins.as_deref().unwrap_or_default();
                for l in list
                    .iter()
                    .filter(|l| matches(&l.name) || matches(&l.vendor))
                {
                    let r = ui.add(
                        egui::Button::selectable(false, l.name.as_str())
                            .right_text(
                                RichText::new(plugin_format(&l.id))
                                    .size(9.0)
                                    .color(p.text_muted),
                            )
                            .truncate()
                            .min_size(vec2(ui.available_width(), 0.0)),
                    );
                    if r.on_hover_text(l.vendor.as_str()).clicked() {
                        picked = Some(l.as_effect());
                    }
                    first.get_or_insert_with(|| l.as_effect());
                }
                if plugins.is_some() && list.is_empty() {
                    ui.label(RichText::new(tr("No effect plugins found.")).color(p.text_muted));
                }
            });
        if self.plugins_available() {
            ui.separator();
            let label = if plugins.is_some() {
                tr("Rescan")
            } else {
                tr("Scan for plugins")
            };
            if ui.button(label).clicked() {
                self.scan_plugins();
            }
        }
        if enter && picked.is_none() {
            picked = first;
        }
        if picked.is_some() {
            self.mixer.search.clear();
            ui.close();
        }
        picked
    }

    /// The rack: everything about the selected mixer track.
    pub(super) fn effect_rack(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let index = self.mixer.selected;
        let Some(track) = self.project.mixer.track(index).cloned() else {
            self.mixer.selected = 0;
            return;
        };
        self.rack_title(ui, index, &track);
        if index > 0 {
            ui.add_space(4.0);
            self.rack_inputs(ui, index);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            heading(ui, &p, tr("EFFECTS"));
            let any = track.effects.iter().any(Option::is_some);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if any
                    && widgets::power(ui, &p, !track.fx_off, 16.0)
                        .on_hover_text(tr("Effects on or off for this track"))
                        .clicked()
                {
                    self.edit_track(index, |t| t.fx_off = !t.fx_off);
                }
            });
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for slot in 0..FX_SLOTS {
                self.slot_row(ui, index, slot, &track);
            }
        });
        if index > 0 {
            let c = send_controls(ui, &p, &self.project, index, &track);
            self.apply_track_change(index, c);
        } else {
            self.limiter_control(ui);
        }
    }

    /// Colour button and editable name.
    fn rack_title(&mut self, ui: &mut Ui, index: u8, track: &MixerTrack) {
        let p = self.palette;
        ui.horizontal(|ui| {
            let (rect, r) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
            ui.painter().rect_filled(
                rect.shrink(1.0),
                CornerRadius::same(5),
                track.color.map_or(p.line_subtle, color32),
            );
            if r.hovered() {
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(6),
                    Stroke::new(1.0, p.text_primary),
                    egui::StrokeKind::Inside,
                );
            }
            let r = r.on_hover_text(tr("Track colour"));
            Popup::menu(&r).show(|ui| {
                let mut c = track.color;
                if color_swatches(ui, &p, &mut c) {
                    self.edit_track(index, |t| t.color = c);
                    ui.close();
                }
            });
            if index == 0 {
                ui.label(RichText::new("Master").strong().color(p.text_primary));
                return;
            }
            let buf = self.mixer.name.get_or_insert_with(|| track.name.clone());
            let field = ui.add(egui::TextEdit::singleline(buf).desired_width(f32::INFINITY));
            let name = buf.trim().to_owned();
            if std::mem::take(&mut self.mixer.focus_name) {
                field.request_focus();
            }
            if field.lost_focus() {
                let name = if name.is_empty() {
                    route_label(index)
                } else {
                    name
                };
                if name != track.name {
                    self.edit_track(index, |t| t.name = name);
                }
            }
            if !field.has_focus() {
                self.mixer.name = None;
            }
        });
    }

    /// What feeds insert `index`: channels and Playlist tracks, each removable, and a
    /// menu that adds more.
    fn rack_inputs(&mut self, ui: &mut Ui, index: u8) {
        let p = self.palette;
        let mut cmd = None;
        let route_track = |project: &Project, t: u16, insert: u8| {
            let mut settings = project.playlist.track(t);
            settings.insert = insert;
            Command::SetPlaylistTrack { track: t, settings }
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            heading(ui, &p, tr("INPUTS"));
            let chip = |ui: &mut Ui, name: &str| {
                ui.add(egui::Button::new(
                    RichText::new(format!("{name} ×")).size(10.5),
                ))
                .on_hover_text(tr("Send it to the master instead"))
                .clicked()
            };
            for c in self.project.channels.iter().filter(|c| c.insert == index) {
                if chip(ui, &c.name) {
                    cmd = Some(Command::SetChannelInsert {
                        channel: c.id,
                        insert: 0,
                    });
                }
            }
            for t in 0..PLAYLIST_TRACKS {
                if self.project.playlist.track(t).insert == index
                    && chip(ui, &playlist_name(&self.project, t))
                {
                    cmd = Some(route_track(&self.project, t, 0));
                }
            }
            ui.menu_button(RichText::new(tr("+ Add")).size(10.5), |ui| {
                heading(ui, &p, tr("PLAYLIST TRACKS (AUDIO)"));
                for t in 0..PLAYLIST_TRACKS {
                    if self.project.playlist.track(t).insert != index
                        && ui.button(playlist_name(&self.project, t)).clicked()
                    {
                        cmd = Some(route_track(&self.project, t, index));
                        ui.close();
                    }
                }
                ui.separator();
                heading(ui, &p, tr("CHANNELS"));
                for c in self.project.channels.iter().filter(|c| c.insert != index) {
                    if ui.button(c.name.as_str()).clicked() {
                        cmd = Some(Command::SetChannelInsert {
                            channel: c.id,
                            insert: index,
                        });
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(tr("Choose what plays through this insert"));
        });
        if let Some(c) = cmd {
            self.edit(c);
        }
    }

    /// One slot: on/off switch, effect name, menu and mix knob. An empty slot is one
    /// button that opens the effect picker.
    #[allow(clippy::too_many_lines)] // one row, left to right
    fn slot_row(&mut self, ui: &mut Ui, index: u8, slot: usize, track: &MixerTrack) {
        const H: f32 = 24.0;
        let p = self.palette;
        let mut action = None;
        let mut change = TrackChange::None;
        let (row, bg) = ui.allocate_exact_size(vec2(ui.available_width(), H), Sense::hover());
        let settings = track.slots[slot];
        ui.painter()
            .rect_filled(row, CornerRadius::same(4), p.bg_surface);
        let id = ui.scope_id().with(("slot", index, slot));
        if let Some(effect) = &track.effects[slot] {
            let active = track.slot_active(slot);
            let power = Rect::from_min_size(row.min, vec2(24.0, H)).shrink(4.0);
            place(ui, power, |ui| {
                if widgets::power(ui, &p, !settings.off, 16.0)
                    .on_hover_text(tr("Switch the effect on or off (it stays in the chain)"))
                    .clicked()
                {
                    change = TrackChange::commit(track, |t| t.slots[slot].off = !t.slots[slot].off);
                }
            });
            let knob =
                Rect::from_center_size(pos2(row.right() - 13.0, row.center().y), vec2(20.0, 20.0));
            place(ui, knob, |ui| {
                let (r, e) = widgets::knob(ui, &p, settings.mix, 0.0..=1.0, 1.0, 20.0);
                r.on_hover_text(format!("{} {:.0}%", tr("Mix"), settings.mix * 100.0));
                if !matches!(e, KnobEdit::None) {
                    change = TrackChange::from_knob(e, track, |t, v| t.slots[slot].mix = v);
                }
            });
            let arrow =
                Rect::from_center_size(pos2(knob.left() - 13.0, row.center().y), vec2(18.0, 18.0));
            let arrow = place(ui, arrow, |ui| {
                widgets::glyph_button(ui, &p, Glyph::Down, false, 18.0)
            });
            let name_rect = Rect::from_min_max(
                pos2(power.right() + 4.0, row.top()),
                pos2(arrow.rect.left() - 2.0, row.bottom()),
            );
            let name = ui
                .interact(name_rect, id, Sense::click_and_drag())
                .on_hover_text(format!(
                    "{}\n{}",
                    effect.name(),
                    tr("Click: open · drag: change the order · right-click: more")
                ));
            if name.hovered() {
                ui.painter()
                    .rect_filled(name_rect, CornerRadius::same(4), p.bg_raised);
            }
            let mut job = egui::text::LayoutJob::simple_singleline(
                effect.name().to_owned(),
                FontId::proportional(12.0),
                if active { p.text_primary } else { p.text_muted },
            );
            if !active {
                job.sections[0].format.strikethrough = Stroke::new(1.0, p.text_muted);
            }
            job.wrap = egui::text::TextWrapping::truncate_at_width(name_rect.width() - 8.0);
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(
                pos2(
                    name_rect.left() + 4.0,
                    row.center().y - galley.size().y * 0.5,
                ),
                galley,
                p.text_primary,
            );
            if name.clicked() {
                action = Some(SlotAction::Open);
            }
            name.dnd_set_drag_payload(DraggedSlot(index, slot));
            name.context_menu(|ui| self.slot_menu(ui, slot, effect, &mut action));
            Popup::menu(&arrow)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.slot_menu(ui, slot, effect, &mut action));
        } else {
            let next = track.effects[..slot].iter().all(Option::is_some);
            let button = ui.interact(row, id, Sense::click());
            let button = button.on_hover_text(tr("Add an effect or plugin here"));
            if button.hovered() {
                ui.painter()
                    .rect_filled(row, CornerRadius::same(4), p.bg_raised);
            }
            // The next free slot spells out what the others only number.
            let (text, color) = if next || button.hovered() {
                (tr("+ Add effect or plugin").to_owned(), p.accent_ion)
            } else {
                (format!("{} {}", tr("Slot"), slot + 1), p.text_muted)
            };
            ui.painter().text(
                pos2(row.left() + 10.0, row.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(12.0),
                color,
            );
            if button.clicked() {
                self.mixer.search.clear();
            }
            Popup::menu(&button)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    if let Some(e) = self.effect_picker(ui) {
                        action = Some(SlotAction::Set(e));
                    }
                });
        }

        // Effects dragged within the chain, and plugins from the browser, land here.
        let from = bg
            .dnd_hover_payload::<DraggedSlot>()
            .filter(|d| d.0 == index)
            .map(|d| d.1);
        let target = Stroke::new(1.5, p.accent_pulse);
        if let Some(from) = from
            && from != slot
        {
            let y = if from < slot {
                row.bottom() + 1.5
            } else {
                row.top() - 1.5
            };
            ui.painter()
                .line_segment([pos2(row.left(), y), pos2(row.right(), y)], target);
        }
        if bg.dnd_hover_payload::<PluginListing>().is_some() {
            ui.painter()
                .rect_stroke(row, CornerRadius::same(4), target, egui::StrokeKind::Inside);
        }
        if let Some(from) = from
            && bg.dnd_release_payload::<DraggedSlot>().is_some()
        {
            self.move_effect(index, from, slot);
            return;
        }
        if let Some(l) = bg.dnd_release_payload::<PluginListing>() {
            action = Some(SlotAction::Set(l.as_effect()));
        }

        self.apply_track_change(index, change);
        match action {
            Some(SlotAction::Set(e)) => self.set_effect(index, slot, Some(e)),
            Some(SlotAction::Remove) => self.set_effect(index, slot, None),
            Some(SlotAction::Move(to)) => self.move_effect(index, slot, to),
            Some(SlotAction::Open) => self.mixer.open = Some((index, slot)),
            Some(SlotAction::Parameters) => self.fx_editing = Some((index, slot)),
            None => {}
        }
    }

    /// The menu of a slot that holds `effect`.
    fn slot_menu(
        &mut self,
        ui: &mut Ui,
        slot: usize,
        effect: &Effect,
        action: &mut Option<SlotAction>,
    ) {
        let mut item = |ui: &mut Ui, enabled: bool, text: &str, a: SlotAction| {
            if ui.add_enabled(enabled, egui::Button::new(text)).clicked() {
                *action = Some(a);
                ui.close();
            }
        };
        item(ui, true, tr("Open"), SlotAction::Open);
        if effect.is_plugin() {
            item(
                ui,
                true,
                tr("Automate a parameter…"),
                SlotAction::Parameters,
            );
        }
        item(
            ui,
            slot > 0,
            tr("Move up"),
            SlotAction::Move(slot.saturating_sub(1)),
        );
        item(
            ui,
            slot + 1 < FX_SLOTS,
            tr("Move down"),
            SlotAction::Move((slot + 1).min(FX_SLOTS - 1)),
        );
        ui.separator();
        item(ui, true, tr("Remove"), SlotAction::Remove);
        let mut picked = None;
        let menu = ui.menu_button(tr("Replace with"), |ui| {
            picked = self.effect_picker(ui);
        });
        if menu.response.clicked() {
            self.mixer.search.clear();
        }
        if let Some(e) = picked {
            *action = Some(SlotAction::Set(e));
            ui.close();
        }
    }

    /// The master limiter's ceiling.
    fn limiter_control(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let c = self.project.mixer.limiter_ceiling_db;
        ui.add_space(6.0);
        let edit = ui
            .horizontal(|ui| {
                heading(ui, &p, tr("LIMITER"));
                let (r, e) = widgets::knob(ui, &p, c, -12.0..=0.0, -0.3, 24.0);
                r.on_hover_text(tr("The master never gets louder than this"));
                ui.label(
                    RichText::new(format!("{c:.1} dBFS"))
                        .size(10.0)
                        .monospace()
                        .color(p.text_primary),
                );
                e
            })
            .inner;
        match edit {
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

    /// The name of a dragged effect or plugin, next to the pointer.
    pub(in super::super) fn dragged_label(&self, ui: &Ui) {
        let ctx = ui.ctx();
        let name = if let Some(d) = DragAndDrop::payload::<DraggedSlot>(ctx) {
            self.project
                .mixer
                .track(d.0)
                .and_then(|t| t.effects[d.1].as_ref())
                .map(|e| e.name().to_owned())
        } else {
            DragAndDrop::payload::<PluginListing>(ctx).map(|l| l.name.clone())
        };
        let (Some(name), Some(pos)) = (name, ctx.pointer_interact_pos()) else {
            return;
        };
        let p = self.palette;
        egui::Area::new(egui::Id::unique("dragged-effect"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + vec2(12.0, 4.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.accent_ion.gamma_multiply(0.9))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(vec2(6.0, 3.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(name).color(p.bg_base).size(12.0));
                    });
            });
    }
}

/// The SENDS block of insert `index`: one level knob per send (right-click removes it)
/// and a menu that adds a send to a higher-numbered insert.
fn send_controls(
    ui: &mut Ui,
    p: &Palette,
    project: &Project,
    index: u8,
    track: &MixerTrack,
) -> TrackChange {
    let mut change = TrackChange::None;
    let free: Vec<u8> = (index + 1..=MIXER_INSERTS)
        .filter(|to| !track.sends.iter().any(|s| s.to == *to))
        .collect();
    if track.sends.is_empty() && free.is_empty() {
        return change;
    }
    ui.add_space(4.0);
    heading(ui, p, tr("SENDS"));
    for (k, send) in track.sends.iter().enumerate() {
        ui.horizontal(|ui| {
            let (r, e) = widgets::knob(ui, p, send.level, 0.0..=1.0, 0.5, 20.0);
            r.on_hover_text(format!("{:.0}%", send.level * 100.0));
            if !matches!(e, KnobEdit::None) {
                change = TrackChange::from_knob(e, track, |t, v| t.sends[k].level = v);
            }
            ui.label(RichText::new(insert_name(project, send.to)).size(11.0));
            if ui
                .small_button("×")
                .on_hover_text(tr("Remove send"))
                .clicked()
            {
                change = TrackChange::commit(track, |t| {
                    t.sends.remove(k);
                });
            }
        });
    }
    if track.sends.len() < MAX_SENDS && !free.is_empty() {
        ui.menu_button(RichText::new(tr("+ Send")).size(10.5), |ui| {
            for to in free {
                if ui.button(insert_name(project, to)).clicked() {
                    change = TrackChange::commit(track, |t| {
                        t.sends.push(TrackSend { to, level: 0.5 });
                    });
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(tr("Send this insert to a bus (a higher-numbered insert)"));
    }
    change
}
