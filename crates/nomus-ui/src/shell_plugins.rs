//! The plugin list in the browser and the plugin instances behind plugin channels.

use std::collections::{HashMap, HashSet};

use egui::{RichText, Ui};
use nomus_core::{
    AutomationTarget, Channel, ChannelId, Command, Effect, FX_SLOTS, Instrument, PluginOwner,
};
use nomus_engine::{EngineCommand, OfflinePlugins, PlanVoice, PluginVoice, RenderPlan};

use super::Shell;

/// Effect plugins by mixer slot (track, slot): plugin id and saved state.
type SlotPlugins = HashMap<(u8, usize), (String, Option<Vec<u8>>)>;

/// A plugin the backend found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginListing {
    /// Plugin id (a CLAP id, or `vst3:` and the class id).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Vendor, possibly empty.
    pub vendor: String,
    /// `true` for instruments (played from the Channel Rack).
    pub instrument: bool,
    /// `true` for audio effects (used in mixer slots).
    pub effect: bool,
}

/// An automatable plugin parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamListing {
    /// CLAP parameter id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Default value, normalized `0.0..=1.0` over the parameter's range.
    pub default: f32,
}

/// The format name of plugin `id`, for display.
pub(super) fn plugin_format(id: &str) -> &'static str {
    if id.starts_with("vst3:") {
        "VST3"
    } else {
        "CLAP"
    }
}

/// Finds and runs plugins. Implemented by the app (on top of `nomus-plugins`), so the UI
/// crate does not load plugin code itself.
pub trait PluginBackend {
    /// Scans the standard plugin folders. Loads every bundle: slow, call on demand.
    fn scan(&mut self) -> Vec<PluginListing>;
    /// Creates and activates an instance of plugin `id`, restoring `state` if given, and
    /// wraps it for the engine.
    fn instantiate(
        &mut self,
        id: &str,
        state: Option<&[u8]>,
        sample_rate: f32,
    ) -> Result<PluginVoice, String>;
    /// The current state of the instance behind the voice tagged `tag`.
    fn save_state(&mut self, tag: u64) -> Option<Vec<u8>>;
    /// Takes back a voice the engine retired and deactivates its instance.
    fn retire(&mut self, voice: PluginVoice);
    /// Whether the instance tagged `tag` has an editor window Nomus can open.
    fn has_editor(&mut self, tag: u64) -> bool;
    /// Whether the editor of instance `tag` is open.
    fn editor_open(&self, tag: u64) -> bool;
    /// Opens the editor of instance `tag` in its own window.
    fn open_editor(&mut self, tag: u64, title: &str) -> Result<(), String>;
    /// Closes the editor of instance `tag`.
    fn close_editor(&mut self, tag: u64);
    /// Main-thread housekeeping for every instance (timers, callbacks, closed
    /// windows). Returns how soon it wants to run again, if at all.
    fn tick(&mut self) -> Option<std::time::Duration>;
    /// The automatable parameters of instance `tag`.
    fn params(&mut self, tag: u64) -> Vec<ParamListing> {
        let _ = tag;
        Vec::new()
    }
}

/// Plugin state owned by the shell.
#[derive(Default)]
pub(super) struct PluginState {
    backend: Option<Box<dyn PluginBackend>>,
    /// Result of the last scan (`None` = not scanned yet this session).
    listing: Option<Vec<PluginListing>>,
    /// Plugin id and voice tag installed in the engine per channel.
    installed: HashMap<ChannelId, (String, u64)>,
    /// Instances that failed to start, not retried until the next scan.
    failed: HashSet<(ChannelId, String)>,
    /// Plugin id and voice tag installed in the engine per mixer slot (track, slot).
    fx_installed: HashMap<(u8, usize), (String, u64)>,
    /// Effect plugins that failed to start, not retried until the next scan.
    fx_failed: HashSet<((u8, usize), String)>,
    /// Parameters per instance tag, read once.
    params: HashMap<u64, Vec<ParamListing>>,
    /// Parameter names by plugin and id, for automation clip titles.
    pub(super) param_names: HashMap<(PluginOwner, u32), String>,
    /// Parameter picked in each plugin window.
    param_pick: HashMap<PluginOwner, usize>,
    /// Whether the browser shows plugins instead of samples.
    pub(super) showing: bool,
}

impl std::fmt::Debug for PluginState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginState")
            .field("backend", &self.backend.is_some())
            .field("listed", &self.listing.as_ref().map(Vec::len))
            .field("installed", &self.installed.len())
            .finish_non_exhaustive()
    }
}

/// Fresh plugin instances for an export, from the shell's backend.
pub struct ExportPlugins<'a> {
    backend: Option<&'a mut Box<dyn PluginBackend>>,
    /// Plugin id and state per channel of the project being exported.
    ids: HashMap<ChannelId, (String, Option<Vec<u8>>)>,
    /// Plugin id and state per mixer slot (track, slot) of the project being exported.
    fx_ids: SlotPlugins,
    /// Plugins that failed to start, reported once by the caller.
    pub errors: Vec<String>,
}

impl std::fmt::Debug for ExportPlugins<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportPlugins")
            .field("backend", &self.backend.is_some())
            .field("ids", &self.ids)
            .field("fx_ids", &self.fx_ids)
            .field("errors", &self.errors)
            .finish()
    }
}

impl OfflinePlugins for ExportPlugins<'_> {
    fn voices(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(ChannelId, PluginVoice)> {
        let Some(backend) = self.backend.as_mut() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ch in &plan.channels {
            let PlanVoice::Plugin(channel) = ch.voice else {
                continue;
            };
            if ch.gain_l == 0.0 && ch.gain_r == 0.0 {
                continue; // muted, or not part of this stem
            }
            let Some((id, state)) = self.ids.get(&channel) else {
                continue;
            };
            match backend.instantiate(id, state.as_deref(), sample_rate) {
                Ok(v) => out.push((channel, v)),
                Err(e) => {
                    let msg = format!("Plugin {id} left out of the export: {e}");
                    if !self.errors.contains(&msg) {
                        self.errors.push(msg);
                    }
                }
            }
        }
        out
    }

    fn retire(&mut self, voice: PluginVoice) {
        if let Some(backend) = self.backend.as_mut() {
            backend.retire(voice);
        }
    }

    fn effects(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(usize, usize, PluginVoice)> {
        let Some(backend) = self.backend.as_mut() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (&(track, slot), (id, state)) in &self.fx_ids {
            let t = usize::from(track);
            if !plan.mixer.tracks.get(t).is_some_and(|p| p.plugins[slot]) {
                continue;
            }
            match backend.instantiate(id, state.as_deref(), sample_rate) {
                Ok(v) => out.push((t, slot, v)),
                Err(e) => {
                    let msg = format!("Plugin {id} left out of the export: {e}");
                    if !self.errors.contains(&msg) {
                        self.errors.push(msg);
                    }
                }
            }
        }
        out
    }
}

/// Every effect plugin in the project's mixer: (track, slot) to (id, state).
fn wanted_effects(project: &nomus_core::Project) -> SlotPlugins {
    let mut out = HashMap::new();
    for index in 0..=nomus_core::MIXER_INSERTS {
        let Some(track) = project.mixer.track(index) else {
            continue;
        };
        for (slot, e) in track.effects.iter().enumerate().take(FX_SLOTS) {
            if let Some(Effect::Plugin { id, state, .. }) = e {
                out.insert(
                    (index, slot),
                    (id.clone(), state.as_ref().map(|s| s.0.clone())),
                );
            }
        }
    }
    out
}

impl Shell {
    /// Plugin instances for exporting the current project (silent plugin channels when
    /// hosting is unavailable).
    pub fn export_plugins(&mut self) -> ExportPlugins<'_> {
        self.capture_plugin_states();
        let ids = self
            .project
            .channels
            .iter()
            .filter_map(|c| match &c.instrument {
                Instrument::Plugin { id, state, .. } => {
                    Some((c.id, (id.clone(), state.as_ref().map(|s| s.0.clone()))))
                }
                _ => None,
            })
            .collect();
        let fx_ids = wanted_effects(&self.project);
        ExportPlugins {
            backend: self.plugins.backend.as_mut(),
            ids,
            fx_ids,
            errors: Vec::new(),
        }
    }

    /// Copies the state of every running plugin instance into its channel, so saving
    /// the project keeps it. Call before saving. Not an undoable edit.
    pub fn capture_plugin_states(&mut self) {
        let Some(backend) = self.plugins.backend.as_mut() else {
            return;
        };
        for ch in &mut self.project.channels {
            let Some((_, tag)) = self.plugins.installed.get(&ch.id) else {
                continue;
            };
            if let Instrument::Plugin { state, .. } = &mut ch.instrument
                && let Some(bytes) = backend.save_state(*tag)
            {
                *state = Some(nomus_core::PluginState(bytes));
            }
        }
        for (&(index, slot), (_, tag)) in &self.plugins.fx_installed {
            if let Some(track) = self.project.mixer.track_mut(index)
                && let Some(Some(Effect::Plugin { state, .. })) = track.effects.get_mut(slot)
                && let Some(bytes) = backend.save_state(*tag)
            {
                *state = Some(nomus_core::PluginState(bytes));
            }
        }
    }

    /// Enables plugin hosting.
    pub fn set_plugin_backend(&mut self, backend: Box<dyn PluginBackend>) {
        self.plugins.backend = Some(backend);
        self.plan_dirty = true;
    }

    /// Starts plugin instances for new plugin channels and removes those of channels that
    /// are gone or changed. Call before sending a plan.
    pub(super) fn sync_plugins(&mut self) {
        let Some(sample_rate) = self
            .engine
            .as_ref()
            .map(nomus_engine::EngineHandle::sample_rate)
        else {
            return;
        };
        let wanted: HashMap<ChannelId, (String, Option<Vec<u8>>)> = self
            .project
            .channels
            .iter()
            .filter_map(|c| match &c.instrument {
                Instrument::Plugin { id, state, .. } => {
                    Some((c.id, (id.clone(), state.as_ref().map(|s| s.0.clone()))))
                }
                _ => None,
            })
            .collect();
        let stale: Vec<ChannelId> = self
            .plugins
            .installed
            .iter()
            .filter(|(ch, (id, _))| wanted.get(ch).map(|w| &w.0) != Some(id))
            .map(|(ch, _)| *ch)
            .collect();
        for ch in stale {
            self.plugins.installed.remove(&ch);
            self.send(EngineCommand::SetPlugin {
                channel: ch,
                voice: None,
            });
        }
        let Some(backend) = self.plugins.backend.as_mut() else {
            return;
        };
        let mut started = Vec::new();
        let mut errors = Vec::new();
        for (ch, (id, state)) in wanted {
            if self.plugins.installed.contains_key(&ch)
                || self.plugins.failed.contains(&(ch, id.clone()))
            {
                continue;
            }
            match backend.instantiate(&id, state.as_deref(), sample_rate) {
                Ok(voice) => started.push((ch, id, voice)),
                Err(e) => {
                    tracing::warn!(plugin = %id, error = %e, "plugin failed to start");
                    errors.push(format!("Could not start plugin {id}: {e}"));
                    self.plugins.failed.insert((ch, id));
                }
            }
        }
        for (ch, id, voice) in started {
            self.plugins.installed.insert(ch, (id, voice.tag()));
            self.send(EngineCommand::SetPlugin {
                channel: ch,
                voice: Some(Box::new(voice)),
            });
        }
        for e in errors {
            self.notify(e, true);
        }
        self.sync_effect_plugins(sample_rate);
    }

    /// Like [`Shell::sync_plugins`], for effect plugins in mixer slots.
    fn sync_effect_plugins(&mut self, sample_rate: f32) {
        let wanted = wanted_effects(&self.project);
        let stale: Vec<(u8, usize)> = self
            .plugins
            .fx_installed
            .iter()
            .filter(|(key, (id, _))| wanted.get(key).map(|w| &w.0) != Some(id))
            .map(|(key, _)| *key)
            .collect();
        for (track, slot) in stale {
            self.plugins.fx_installed.remove(&(track, slot));
            self.send(EngineCommand::SetFxPlugin {
                track: usize::from(track),
                slot,
                voice: None,
            });
        }
        let Some(backend) = self.plugins.backend.as_mut() else {
            return;
        };
        let mut started = Vec::new();
        let mut errors = Vec::new();
        for (key, (id, state)) in wanted {
            if self.plugins.fx_installed.contains_key(&key)
                || self.plugins.fx_failed.contains(&(key, id.clone()))
            {
                continue;
            }
            match backend.instantiate(&id, state.as_deref(), sample_rate) {
                Ok(voice) => started.push((key, id, voice)),
                Err(e) => {
                    tracing::warn!(plugin = %id, error = %e, "effect plugin failed to start");
                    errors.push(format!("Could not start plugin {id}: {e}"));
                    self.plugins.fx_failed.insert((key, id));
                }
            }
        }
        for ((track, slot), id, voice) in started {
            self.plugins
                .fx_installed
                .insert((track, slot), (id, voice.tag()));
            self.send(EngineCommand::SetFxPlugin {
                track: usize::from(track),
                slot,
                voice: Some(Box::new(voice)),
            });
        }
        for e in errors {
            self.notify(e, true);
        }
    }

    /// Effect plugins found by the last scan (`None` before any scan).
    pub(super) fn effect_listings(&self) -> Option<Vec<PluginListing>> {
        self.plugins
            .listing
            .as_ref()
            .map(|l| l.iter().filter(|l| l.effect).cloned().collect())
    }

    /// Scans for plugins now (from a mixer slot's menu).
    pub(super) fn scan_plugins(&mut self) {
        if let Some(backend) = self.plugins.backend.as_mut() {
            self.plugins.listing = Some(backend.scan());
            self.plugins.failed.clear();
            self.plugins.fx_failed.clear();
            self.plan_dirty = true;
        }
    }

    /// Whether plugin hosting is available.
    pub(super) fn plugins_available(&self) -> bool {
        self.plugins.backend.is_some()
    }

    /// Runs plugin housekeeping; see [`PluginBackend::tick`].
    pub(super) fn tick_plugins(&mut self) -> Option<std::time::Duration> {
        self.plugins.backend.as_mut()?.tick()
    }

    /// Editor controls for the plugin channel `channel`, shown in its instrument window.
    pub(super) fn plugin_editor_controls(&mut self, ui: &mut Ui, channel: ChannelId, title: &str) {
        let tag = self.plugins.installed.get(&channel).map(|(_, t)| *t);
        self.editor_controls(ui, tag, title, PluginOwner::Channel(channel));
    }

    /// Editor controls for the effect plugin in mixer slot (`track`, `slot`).
    pub(super) fn effect_editor_controls(
        &mut self,
        ui: &mut Ui,
        track: u8,
        slot: usize,
        title: &str,
    ) {
        let tag = self
            .plugins
            .fx_installed
            .get(&(track, slot))
            .map(|(_, t)| *t);
        let owner = PluginOwner::Slot {
            track,
            slot: slot as u8,
        };
        self.editor_controls(ui, tag, title, owner);
    }

    fn editor_controls(&mut self, ui: &mut Ui, tag: Option<u64>, title: &str, owner: PluginOwner) {
        let p = self.palette;
        let (Some(tag), Some(backend)) = (tag, self.plugins.backend.as_mut()) else {
            ui.label(RichText::new("Plugin not running.").color(p.state_warn));
            return;
        };
        let mut error = None;
        if !backend.has_editor(tag) {
            ui.label(
                RichText::new("This plugin's editor cannot be shown in its own window yet.")
                    .color(p.text_muted),
            );
        } else if backend.editor_open(tag) {
            if ui.button("Close editor").clicked() {
                backend.close_editor(tag);
            }
        } else if ui.button("Open editor").clicked()
            && let Err(e) = backend.open_editor(tag, title)
        {
            error = Some(format!("Could not open the plugin editor: {e}"));
        }
        if let Some(e) = error {
            self.notify(e, true);
        }
        self.param_automation_controls(ui, tag, owner);
    }

    /// Parameter picker with an "Automate" button that adds an automation clip.
    fn param_automation_controls(&mut self, ui: &mut Ui, tag: u64, owner: PluginOwner) {
        let Some(backend) = self.plugins.backend.as_mut() else {
            return;
        };
        let params = self
            .plugins
            .params
            .entry(tag)
            .or_insert_with(|| backend.params(tag))
            .clone();
        if params.is_empty() {
            return;
        }
        for param in &params {
            self.plugins
                .param_names
                .entry((owner, param.id))
                .or_insert_with(|| param.name.clone());
        }
        let pick = self.plugins.param_pick.entry(owner).or_default();
        *pick = (*pick).min(params.len() - 1);
        let mut add = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("param_pick", owner))
                .width(180.0)
                .selected_text(params[*pick].name.as_str())
                .show_ui(ui, |ui| {
                    for (i, param) in params.iter().enumerate() {
                        ui.selectable_value(pick, i, param.name.as_str());
                    }
                });
            add = ui
                .button("Automate")
                .on_hover_text("Adds an automation clip for this parameter to the Playlist")
                .clicked();
        });
        if add {
            let param = &params[*pick];
            let target = AutomationTarget::PluginParam {
                owner,
                param: param.id,
            };
            self.add_automation_clip_at(target, param.default);
        }
    }

    /// Hands voices the engine gave back to the backend for deactivation.
    pub(super) fn retire_plugins(&mut self) {
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        let retired = engine.take_retired_plugins();
        if let Some(backend) = self.plugins.backend.as_mut() {
            for voice in retired {
                backend.retire(voice);
            }
        }
    }

    fn add_plugin_channel(&mut self, listing: &PluginListing) {
        let channel = Channel::new(
            ChannelId(self.project.next_id),
            listing.name.clone(),
            Instrument::Plugin {
                id: listing.id.clone(),
                name: listing.name.clone(),
                state: None,
            },
        );
        let index = self.project.channels.len();
        self.edit(Command::AddChannel {
            index,
            channel,
            rows: Vec::new(),
            notes: Vec::new(),
        });
    }

    /// The plugin list.
    pub(super) fn plugin_browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let Some(backend) = self.plugins.backend.as_mut() else {
            ui.label(RichText::new("Plugins unavailable.").color(p.text_muted));
            return;
        };
        let scanned = self.plugins.listing.is_some();
        if ui
            .button(if scanned {
                "Rescan"
            } else {
                "Scan for plugins"
            })
            .on_hover_text("Looks for CLAP and VST3 plugins in the standard folders")
            .clicked()
        {
            self.plugins.listing = Some(backend.scan());
            self.plugins.failed.clear();
            self.plugins.fx_failed.clear();
            self.plan_dirty = true;
        }
        let Some(listing) = self.plugins.listing.clone() else {
            ui.label(
                RichText::new("Plugins are scanned on request, never at start-up.")
                    .color(p.text_muted),
            );
            return;
        };
        let mut add = None;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 80.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if listing.is_empty() {
                    ui.label(RichText::new("No CLAP or VST3 plugins found.").color(p.text_muted));
                }
                for l in &listing {
                    let tip = if l.vendor.is_empty() {
                        l.id.clone()
                    } else {
                        format!("{} · {}", l.vendor, l.id)
                    };
                    if l.instrument {
                        let r = ui
                            .selectable_label(false, l.name.as_str())
                            .on_hover_text(format!("{tip}\nDouble-click to add to the rack"));
                        if r.double_clicked() {
                            add = Some(l.clone());
                        }
                        r.context_menu(|ui| {
                            if ui.button("Add to Channel Rack").clicked() {
                                add = Some(l.clone());
                                ui.close();
                            }
                        });
                    } else {
                        ui.label(RichText::new(l.name.as_str()).color(p.text_muted))
                            .on_hover_text(if l.effect {
                                format!("{tip}\nEffect: add it from a mixer slot (right-click)")
                            } else {
                                format!("{tip}\nNot an instrument or audio effect")
                            });
                    }
                }
            });
        if let Some(l) = add {
            self.add_plugin_channel(&l);
        }
    }
}
