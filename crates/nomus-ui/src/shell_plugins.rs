//! The plugin list in the browser and the plugin instances behind plugin channels.

use std::collections::{HashMap, HashSet};

use egui::{RichText, Ui};
use nomus_core::{
    AutomationTarget, Channel, ChannelId, Command, Effect, FX_SLOTS, Instrument, PluginOwner,
};
use nomus_engine::{EngineCommand, OfflinePlugins, PlanVoice, PluginVoice, RenderPlan};

use super::mixer::insert_name;
use super::{Shell, Tab};
use crate::i18n::tr;
use crate::theme::Palette;
use crate::widgets::{self, Glyph};

/// An effect plugin the project wants in a mixer slot.
#[derive(Debug)]
struct SlotPlugin {
    id: String,
    /// See [`nomus_core::SlotSettings::uid`].
    uid: u32,
    state: Option<Vec<u8>>,
}

/// Effect plugins by mixer slot (track, slot).
type SlotPlugins = HashMap<(u8, usize), SlotPlugin>;

/// An effect plugin running in the engine.
#[derive(Debug)]
struct InstalledEffect {
    id: String,
    uid: u32,
    /// Its voice tag.
    tag: u64,
}

impl InstalledEffect {
    fn is(&self, want: &SlotPlugin) -> bool {
        self.id == want.id && self.uid == want.uid
    }
}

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
    /// The plugins found by an earlier scan, if remembered, without loading any.
    fn remembered(&mut self) -> Option<Vec<PluginListing>> {
        None
    }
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
    /// Instances that asked to be activated again since the last call (their latency
    /// changed, for example).
    fn restart_requests(&mut self) -> Vec<u64> {
        Vec::new()
    }
    /// Takes back a voice the engine retired and activates its instance again, keeping
    /// its tag, settings and open editor.
    fn reactivate(&mut self, voice: PluginVoice, sample_rate: f32) -> Result<PluginVoice, String> {
        let _ = sample_rate;
        self.retire(voice);
        Err("cannot be restarted".to_owned())
    }
    /// The automatable parameters of instance `tag`.
    fn params(&mut self, tag: u64) -> Vec<ParamListing> {
        let _ = tag;
        Vec::new()
    }
}

/// Whose plugin was removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Removed {
    Channel(ChannelId),
    /// An effect, by [`nomus_core::SlotSettings::uid`].
    Effect(u32),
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
    /// Effect plugins running in the engine per mixer slot (track, slot).
    fx_installed: HashMap<(u8, usize), InstalledEffect>,
    /// Effect plugins that failed to start, not retried until the next scan.
    fx_failed: HashSet<((u8, usize), String)>,
    /// Parameters per instance tag, read once.
    params: HashMap<u64, Vec<ParamListing>>,
    /// Parameter names by plugin and id, for automation clip titles.
    pub(super) param_names: HashMap<(PluginOwner, u32), String>,
    /// Parameter picked in each plugin window.
    param_pick: HashMap<PluginOwner, usize>,
    /// State of each running instance (by tag) when it started or was last saved, to
    /// notice changes made in its own editor, which are not edits in the history.
    saved_states: HashMap<u64, Option<Vec<u8>>>,
    /// Instances (by tag) taken out of the engine to be activated again.
    restarting: HashSet<u64>,
    /// Last state of instruments and effects taken out of the project, by channel or slot
    /// uid and plugin id: undoing the removal brings them back as they were.
    removed: HashMap<(Removed, String), Vec<u8>>,
    /// Whether the browser shows plugins instead of samples.
    pub(super) showing: bool,
}

impl PluginState {
    /// Keeps the state instance `tag` has now, for when its removal is undone.
    fn keep_removed(&mut self, owner: Removed, id: String, tag: u64) {
        if let Some(state) = self.backend.as_mut().and_then(|b| b.save_state(tag)) {
            self.removed.insert((owner, id), state);
        }
    }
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
        for (&(track, slot), SlotPlugin { id, state, .. }) in &self.fx_ids {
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

/// Every effect plugin in the project's mixer.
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
                    SlotPlugin {
                        id: id.clone(),
                        uid: track.slots[slot].uid,
                        state: state.as_ref().map(|s| s.0.clone()),
                    },
                );
            }
        }
    }
    out
}

/// The slot exchanges (track, slot, slot), in order, that bring every running effect
/// plugin to the slot of the same track where the project now wants it.
fn slot_swaps(
    installed: &HashMap<(u8, usize), InstalledEffect>,
    wanted: &SlotPlugins,
) -> Vec<(u8, usize, usize)> {
    let mut at: HashMap<(u8, usize), &InstalledEffect> =
        installed.iter().map(|(k, v)| (*k, v)).collect();
    let mut slots: Vec<&(u8, usize)> = wanted.keys().collect();
    slots.sort_unstable();
    let mut out = Vec::new();
    for &(track, slot) in slots {
        let want = &wanted[&(track, slot)];
        let holds = |s: usize| at.get(&(track, s)).is_some_and(|i| i.is(want));
        if want.uid == 0 || holds(slot) {
            continue;
        }
        if let Some(from) = (0..FX_SLOTS).find(|s| holds(*s)) {
            let (x, y) = (at.remove(&(track, from)), at.remove(&(track, slot)));
            at.extend(x.map(|v| ((track, slot), v)));
            at.extend(y.map(|v| ((track, from), v)));
            out.push((track, from, slot));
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
        for (&(index, slot), InstalledEffect { tag, .. }) in &self.plugins.fx_installed {
            if let Some(track) = self.project.mixer.track_mut(index)
                && let Some(Some(Effect::Plugin { state, .. })) = track.effects.get_mut(slot)
                && let Some(bytes) = backend.save_state(*tag)
            {
                *state = Some(nomus_core::PluginState(bytes));
            }
        }
    }

    /// Tags of every running instance.
    fn plugin_tags(&self) -> Vec<u64> {
        let channels = self.plugins.installed.values().map(|(_, tag)| *tag);
        let effects = self.plugins.fx_installed.values().map(|i| i.tag);
        channels.chain(effects).collect()
    }

    /// Takes the current state of every running instance as the saved one.
    pub(super) fn remember_plugin_states(&mut self) {
        self.plugins.saved_states.clear();
        self.remember_new_plugin_states();
    }

    /// Notes the state of the instances that have just started.
    fn remember_new_plugin_states(&mut self) {
        let tags = self.plugin_tags();
        let Some(backend) = self.plugins.backend.as_mut() else {
            return;
        };
        let saved = &mut self.plugins.saved_states;
        saved.retain(|tag, _| tags.contains(tag));
        for tag in tags {
            saved.entry(tag).or_insert_with(|| backend.save_state(tag));
        }
    }

    /// Whether a running instance's state differs from the saved one.
    pub(super) fn plugins_changed(&mut self) -> bool {
        let tags = self.plugin_tags();
        let Some(backend) = self.plugins.backend.as_mut() else {
            return false;
        };
        let saved = &self.plugins.saved_states;
        tags.into_iter().any(|tag| {
            saved
                .get(&tag)
                .is_some_and(|state| *state != backend.save_state(tag))
        })
    }

    /// Closes the editor window of every plugin.
    pub(super) fn close_plugin_editors(&mut self) {
        let tags = self.plugin_tags();
        if let Some(backend) = self.plugins.backend.as_mut() {
            for tag in tags {
                if backend.editor_open(tag) {
                    backend.close_editor(tag);
                }
            }
        }
    }

    /// Enables plugin hosting.
    pub fn set_plugin_backend(&mut self, mut backend: Box<dyn PluginBackend>) {
        self.plugins.listing = backend.remembered();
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
            if let Some((id, tag)) = self.plugins.installed.remove(&ch) {
                self.plugins.keep_removed(Removed::Channel(ch), id, tag);
            }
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
        for (ch, (id, mut state)) in wanted {
            if self.plugins.installed.contains_key(&ch)
                || self.plugins.failed.contains(&(ch, id.clone()))
            {
                continue;
            }
            let removed = (Removed::Channel(ch), id.clone());
            if let Some(last) = self.plugins.removed.remove(&removed) {
                state = Some(last);
            }
            match backend.instantiate(&id, state.as_deref(), sample_rate) {
                Ok(voice) => started.push((ch, id, voice)),
                Err(e) => {
                    tracing::warn!(plugin = %id, error = %e, "plugin failed to start");
                    errors.push(crate::i18n::tr_with(
                        "Could not start plugin {}: {}",
                        &[&id, &e],
                    ));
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
        self.remember_new_plugin_states();
    }

    /// Stops every plugin instance (before another project replaces this one). Those the
    /// next project needs start again with [`Shell::sync_plugins`].
    pub(super) fn stop_plugins(&mut self) {
        for (channel, _) in std::mem::take(&mut self.plugins.installed) {
            self.send(EngineCommand::SetPlugin {
                channel,
                voice: None,
            });
        }
        for ((track, slot), _) in std::mem::take(&mut self.plugins.fx_installed) {
            self.send(EngineCommand::SetFxPlugin {
                track: usize::from(track),
                slot,
                voice: None,
            });
        }
        self.plugins.param_names.clear();
        // Nothing of these means the same in another project.
        self.plugins.removed.clear();
        self.plugins.failed.clear();
        self.plugins.fx_failed.clear();
    }

    /// Moves running effect plugins to the slots their effects moved to, so reordering a
    /// chain never restarts them.
    fn follow_moved_effects(&mut self, wanted: &SlotPlugins) {
        for (track, a, b) in slot_swaps(&self.plugins.fx_installed, wanted) {
            self.swap_running_effects(track, a, b);
        }
    }

    fn swap_running_effects(&mut self, track: u8, a: usize, b: usize) {
        fn swap<V>(map: &mut HashMap<(u8, usize), V>, x: (u8, usize), y: (u8, usize)) {
            let (vx, vy) = (map.remove(&x), map.remove(&y));
            map.extend(vx.map(|v| (y, v)));
            map.extend(vy.map(|v| (x, v)));
        }
        swap(&mut self.plugins.fx_installed, (track, a), (track, b));
        self.plugins.param_names = std::mem::take(&mut self.plugins.param_names)
            .into_iter()
            .map(|((owner, param), name)| {
                let owner = match owner {
                    PluginOwner::Slot { track: t, slot } if t == track => PluginOwner::Slot {
                        track,
                        slot: match usize::from(slot) {
                            s if s == a => b as u8,
                            s if s == b => a as u8,
                            _ => slot,
                        },
                    },
                    other => other,
                };
                ((owner, param), name)
            })
            .collect();
        self.send(EngineCommand::SwapFxPlugins {
            track: usize::from(track),
            a,
            b,
        });
    }

    /// Like [`Shell::sync_plugins`], for effect plugins in mixer slots.
    fn sync_effect_plugins(&mut self, sample_rate: f32) {
        let wanted = wanted_effects(&self.project);
        self.follow_moved_effects(&wanted);
        let stale: Vec<(u8, usize)> = self
            .plugins
            .fx_installed
            .iter()
            .filter(|(key, i)| !wanted.get(key).is_some_and(|w| i.is(w)))
            .map(|(key, _)| *key)
            .collect();
        for (track, slot) in stale {
            if let Some(i) = self.plugins.fx_installed.remove(&(track, slot))
                && i.uid != 0
            {
                self.plugins
                    .keep_removed(Removed::Effect(i.uid), i.id, i.tag);
            }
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
        for (key, wanted) in wanted {
            let SlotPlugin { id, uid, mut state } = wanted;
            if self.plugins.fx_installed.contains_key(&key)
                || self.plugins.fx_failed.contains(&(key, id.clone()))
            {
                continue;
            }
            let removed = (Removed::Effect(uid), id.clone());
            if let Some(last) = self.plugins.removed.remove(&removed) {
                state = Some(last);
            }
            match backend.instantiate(&id, state.as_deref(), sample_rate) {
                Ok(voice) => started.push((key, id, uid, voice)),
                Err(e) => {
                    tracing::warn!(plugin = %id, error = %e, "effect plugin failed to start");
                    errors.push(crate::i18n::tr_with(
                        "Could not start plugin {}: {}",
                        &[&id, &e],
                    ));
                    self.plugins.fx_failed.insert((key, id));
                }
            }
        }
        for ((track, slot), id, uid, voice) in started {
            let tag = voice.tag();
            self.plugins
                .fx_installed
                .insert((track, slot), InstalledEffect { id, uid, tag });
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
        let backend = self.plugins.backend.as_mut()?;
        let wait = backend.tick();
        for tag in backend.restart_requests() {
            // Its voice comes back through `retire_plugins`, which starts it again.
            if self.plugins.restarting.insert(tag) {
                self.install_plugin(tag, None);
            }
        }
        wait
    }

    /// Gives the engine the `voice` of instance `tag` (or takes it away) wherever the
    /// project uses that instance. Returns `voice` if it does not any more.
    fn install_plugin(&mut self, tag: u64, voice: Option<PluginVoice>) -> Option<PluginVoice> {
        let channel = self.plugins.installed.iter().find(|(_, i)| i.1 == tag);
        let slot = self.plugins.fx_installed.iter().find(|(_, i)| i.tag == tag);
        let cmd = match (channel, slot) {
            (Some((&channel, _)), _) => EngineCommand::SetPlugin {
                channel,
                voice: voice.map(Box::new),
            },
            (None, Some((&(track, slot), _))) => EngineCommand::SetFxPlugin {
                track: usize::from(track),
                slot,
                voice: voice.map(Box::new),
            },
            (None, None) => return voice,
        };
        self.send(cmd);
        None
    }

    /// Editor controls for the plugin channel `channel`, shown in its instrument window.
    pub(super) fn plugin_editor_controls(&mut self, ui: &mut Ui, channel: ChannelId, title: &str) {
        let tag = self.plugins.installed.get(&channel).map(|(_, t)| *t);
        self.editor_controls(ui, tag, title, PluginOwner::Channel(channel));
    }

    /// Opens the own editor window of the effect plugin in mixer slot (`track`, `slot`),
    /// or closes it when open. `false` when there is none to show.
    pub(super) fn toggle_effect_editor(&mut self, track: u8, slot: usize, title: &str) -> bool {
        let installed = self.plugins.fx_installed.get(&(track, slot));
        let (Some(tag), Some(backend)) = (installed.map(|i| i.tag), self.plugins.backend.as_mut())
        else {
            return false;
        };
        if !backend.has_editor(tag) {
            return false;
        }
        if backend.editor_open(tag) {
            backend.close_editor(tag);
        } else if let Err(e) = backend.open_editor(tag, title) {
            self.notify(
                crate::i18n::tr_with("Could not open the plugin editor: {}", &[&e]),
                true,
            );
            return false;
        }
        true
    }

    /// Editor controls for the effect plugin in mixer slot (`track`, `slot`).
    pub(super) fn effect_editor_controls(
        &mut self,
        ui: &mut Ui,
        track: u8,
        slot: usize,
        title: &str,
    ) {
        let tag = self.plugins.fx_installed.get(&(track, slot)).map(|i| i.tag);
        let owner = PluginOwner::Slot {
            track,
            slot: slot as u8,
        };
        self.editor_controls(ui, tag, title, owner);
    }

    fn editor_controls(&mut self, ui: &mut Ui, tag: Option<u64>, title: &str, owner: PluginOwner) {
        let p = self.palette;
        let (Some(tag), Some(backend)) = (tag, self.plugins.backend.as_mut()) else {
            ui.label(RichText::new(crate::i18n::tr("Plugin not running.")).color(p.state_warn));
            return;
        };
        let mut error = None;
        if !backend.has_editor(tag) {
            ui.label(
                RichText::new(crate::i18n::tr(
                    "This plugin's editor cannot be shown in its own window yet.",
                ))
                .color(p.text_muted),
            );
        } else if backend.editor_open(tag) {
            if ui.button(crate::i18n::tr("Close editor")).clicked() {
                backend.close_editor(tag);
            }
        } else if ui.button(crate::i18n::tr("Open editor")).clicked()
            && let Err(e) = backend.open_editor(tag, title)
        {
            error = Some(crate::i18n::tr_with(
                "Could not open the plugin editor: {}",
                &[&e],
            ));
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
        let sample_rate = engine.sample_rate();
        for voice in engine.take_retired_plugins() {
            let tag = voice.tag();
            let restart = self.plugins.restarting.remove(&tag) && self.plugin_tags().contains(&tag);
            let Some(backend) = self.plugins.backend.as_mut() else {
                return;
            };
            if !restart {
                backend.retire(voice);
                continue;
            }
            match backend.reactivate(voice, sample_rate) {
                Ok(voice) => {
                    self.install_plugin(tag, Some(voice));
                }
                Err(e) => self.notify(
                    crate::i18n::tr_with("Could not restart a plugin: {}", &[&e]),
                    true,
                ),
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

    /// The plugin list: "+" (or a double-click) puts an instrument in the Channel Rack and
    /// an effect in the selected mixer track; effects can also be dragged onto the Mixer.
    pub(super) fn plugin_browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if self.plugins.backend.is_none() {
            ui.label(RichText::new(tr("Plugins unavailable.")).color(p.text_muted));
            return;
        }
        let scan = if self.plugins.listing.is_some() {
            tr("Rescan")
        } else {
            tr("Scan for plugins")
        };
        if ui
            .button(scan)
            .on_hover_text(tr(
                "Looks for CLAP and VST3 plugins in the standard folders",
            ))
            .clicked()
        {
            self.scan_plugins();
        }
        let Some(listing) = self.plugins.listing.clone() else {
            return;
        };
        let target = insert_name(&self.project, self.mixer.selected);
        let mut add = None;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 80.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if listing.is_empty() {
                    ui.label(
                        RichText::new(tr("No CLAP or VST3 plugins found.")).color(p.text_muted),
                    );
                }
                for (title, instrument) in [(tr("INSTRUMENTS"), true), (tr("EFFECTS"), false)] {
                    let mut group = listing
                        .iter()
                        .filter(|l| l.instrument == instrument && (l.instrument || l.effect))
                        .peekable();
                    if group.peek().is_none() {
                        continue;
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(title).size(10.0).color(p.text_muted));
                    for l in group {
                        let to = if instrument {
                            tr("Add to Channel Rack").to_owned()
                        } else {
                            format!("{} {target}", tr("Add to"))
                        };
                        if plugin_row(ui, &p, l, &to) {
                            add = Some(l.clone());
                        }
                    }
                }
            });
        if let Some(l) = add {
            if l.instrument {
                self.add_plugin_channel(&l);
            } else {
                if self.tab != Tab::Mixer && self.dock != Some(Tab::Mixer) {
                    self.tab = Tab::Mixer;
                }
                self.add_effect(self.mixer.selected, l.as_effect());
            }
        }
        if self.tab != Tab::Mixer && self.dock != Some(Tab::Mixer) {
            self.dragged_label(ui);
        }
    }
}

/// One plugin of the browser list, with a "+" button. Returns whether to add it.
fn plugin_row(ui: &mut Ui, p: &Palette, l: &PluginListing, add_text: &str) -> bool {
    let mut add = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        add = widgets::glyph_button(ui, p, Glyph::Plus, false, 20.0)
            .on_hover_text(add_text)
            .clicked();
        let r = ui
            .add(
                egui::Button::selectable(false, l.name.as_str())
                    .truncate()
                    .sense(egui::Sense::click_and_drag()),
            )
            .on_hover_text(format!(
                "{} · {}\n{add_text}",
                l.vendor,
                plugin_format(&l.id)
            ));
        if l.effect {
            r.dnd_set_drag_payload(l.clone());
        }
        add |= r.double_clicked();
        r.context_menu(|ui| {
            if ui.button(add_text).clicked() {
                add = true;
                ui.close();
            }
        });
    });
    add
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_effects_follow_their_slots() {
        // (slot, uid) of the same plugin loaded several times on track 2.
        let id = || "vst3:tune".to_owned();
        let check = |before: &[(usize, u32)], after: &[(usize, u32)]| {
            let mut running: HashMap<_, _> = before
                .iter()
                .map(|&(slot, uid)| {
                    let tag = u64::from(uid);
                    ((2, slot), InstalledEffect { id: id(), uid, tag })
                })
                .collect();
            let wanted: SlotPlugins = after
                .iter()
                .map(|&(slot, uid)| {
                    let state = None;
                    (
                        (2, slot),
                        SlotPlugin {
                            id: id(),
                            uid,
                            state,
                        },
                    )
                })
                .collect();
            for (t, a, b) in slot_swaps(&running, &wanted) {
                let (x, y) = (running.remove(&(t, a)), running.remove(&(t, b)));
                running.extend(x.map(|v| ((t, b), v)));
                running.extend(y.map(|v| ((t, a), v)));
            }
            for &(slot, uid) in after {
                if before.iter().any(|b| b.1 == uid) {
                    assert_eq!(running[&(2, slot)].uid, uid, "{before:?} to {after:?}");
                }
            }
        };
        check(&[(0, 1), (1, 2)], &[(1, 1), (0, 2)]);
        check(&[(0, 1), (1, 2), (2, 3)], &[(0, 2), (1, 3), (2, 1)]);
        check(&[(0, 1), (1, 2), (2, 3)], &[(0, 3), (1, 1), (2, 2)]);
        // Into a gap, and with a new plugin (4) taking the old place.
        check(&[(0, 1)], &[(5, 1)]);
        check(&[(0, 1), (3, 2)], &[(0, 4), (3, 1), (4, 2)]);
    }
}
