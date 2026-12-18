//! The plugin list in the browser and the plugin instances behind plugin channels.

use std::collections::{HashMap, HashSet};

use egui::{RichText, Ui};
use nomus_core::{Channel, ChannelId, Command, Instrument};
use nomus_engine::{EngineCommand, OfflinePlugins, PlanVoice, PluginVoice, RenderPlan};

use super::Shell;

/// A plugin the backend found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginListing {
    /// CLAP plugin id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Vendor, possibly empty.
    pub vendor: String,
    /// `true` for instruments (the only kind Nomus can use so far).
    pub instrument: bool,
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
    /// Plugins that failed to start, reported once by the caller.
    pub errors: Vec<String>,
}

impl std::fmt::Debug for ExportPlugins<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportPlugins")
            .field("backend", &self.backend.is_some())
            .field("ids", &self.ids)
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
        ExportPlugins {
            backend: self.plugins.backend.as_mut(),
            ids,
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
    }

    /// Runs plugin housekeeping; see [`PluginBackend::tick`].
    pub(super) fn tick_plugins(&mut self) -> Option<std::time::Duration> {
        self.plugins.backend.as_mut()?.tick()
    }

    /// Editor controls for the plugin channel `channel`, shown in its instrument window.
    pub(super) fn plugin_editor_controls(&mut self, ui: &mut Ui, channel: ChannelId, title: &str) {
        let p = self.palette;
        let tag = self.plugins.installed.get(&channel).map(|(_, t)| *t);
        let (Some(tag), Some(backend)) = (tag, self.plugins.backend.as_mut()) else {
            ui.label(RichText::new("Plugin not running.").color(p.state_warn));
            return;
        };
        if !backend.has_editor(tag) {
            ui.label(
                RichText::new("This plugin's editor cannot be shown in its own window yet.")
                    .color(p.text_muted),
            );
            return;
        }
        let mut error = None;
        if backend.editor_open(tag) {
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
            .on_hover_text("Looks for CLAP plugins in the standard folders")
            .clicked()
        {
            self.plugins.listing = Some(backend.scan());
            self.plugins.failed.clear();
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
                    ui.label(RichText::new("No CLAP plugins found.").color(p.text_muted));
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
                            .on_hover_text(format!("{tip}\nEffect plugins are not supported yet"));
                    }
                }
            });
        if let Some(l) = add {
            self.add_plugin_channel(&l);
        }
    }
}
