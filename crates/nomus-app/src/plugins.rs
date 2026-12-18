//! The CLAP plugin backend behind the UI's plugin browser and plugin channels.

use std::collections::HashMap;
use std::path::PathBuf;

use nomus_plugins::{HostedPlugin, PluginEntry, PluginKind};
use nomus_ui::{ParamListing, PluginBackend, PluginListing, PluginVoice};

/// Scans, loads and instantiates CLAP plugins.
#[derive(Default)]
pub struct ClapBackend {
    /// Bundle of every plugin id found by the last scan.
    known: HashMap<String, PathBuf>,
    scanned: bool,
    /// Loaded bundles, kept loaded for the session.
    entries: HashMap<PathBuf, PluginEntry>,
    /// Live instances by the tag of their engine voice.
    instances: HashMap<u64, HostedPlugin>,
    next_tag: u64,
}

impl ClapBackend {
    fn entry(&mut self, bundle: &PathBuf) -> Result<PluginEntry, String> {
        if let Some(e) = self.entries.get(bundle) {
            return Ok(e.clone());
        }
        // SAFETY: the bundle sits in a standard CLAP folder, where the user installed it
        // to be run by hosts; loading it is what they asked for by using the plugin.
        let entry = unsafe { nomus_plugins::load_bundle(bundle) }.map_err(|e| e.to_string())?;
        self.entries.insert(bundle.clone(), entry.clone());
        Ok(entry)
    }
}

impl PluginBackend for ClapBackend {
    fn scan(&mut self) -> Vec<PluginListing> {
        let started = std::time::Instant::now();
        let bundles = nomus_plugins::find_bundles(&nomus_plugins::search_paths());
        let mut out = Vec::new();
        self.known.clear();
        for bundle in bundles {
            let entry = match self.entry(&bundle) {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(bundle = %bundle.display(), error = %e, "skipping bundle");
                    continue;
                }
            };
            for info in nomus_plugins::describe(&entry, &bundle) {
                self.known.insert(info.id.clone(), bundle.clone());
                out.push(PluginListing {
                    instrument: info.kind == PluginKind::Instrument,
                    effect: info.kind == PluginKind::Effect,
                    id: info.id,
                    name: info.name,
                    vendor: info.vendor,
                });
            }
        }
        out.sort_by_key(|l| l.name.to_lowercase());
        self.scanned = true;
        tracing::info!(
            plugins = out.len(),
            ms = started.elapsed().as_millis(),
            "plugin scan finished"
        );
        out
    }

    fn instantiate(
        &mut self,
        id: &str,
        state: Option<&[u8]>,
        sample_rate: f32,
    ) -> Result<PluginVoice, String> {
        if !self.known.contains_key(id) && !self.scanned {
            // A project with plugin channels was opened before any scan.
            self.scan();
        }
        let bundle = self
            .known
            .get(id)
            .cloned()
            .ok_or_else(|| "not installed".to_string())?;
        let entry = self.entry(&bundle)?;
        let mut plugin = HostedPlugin::new(entry, id).map_err(|e| e.to_string())?;
        if let Some(state) = state
            && let Err(e) = plugin.load_state(state)
        {
            // Keep the plugin with its defaults rather than losing the channel.
            tracing::warn!(plugin = %id, error = %e, "saved plugin state not restored");
        }
        let processor = plugin
            .activate(f64::from(sample_rate))
            .map_err(|e| e.to_string())?;
        let tag = self.next_tag;
        self.next_tag += 1;
        let params = plugin.params().into_iter().map(|p| (p.id, p.min, p.max));
        let voice = PluginVoice::new(processor, tag).with_params(params);
        self.instances.insert(tag, plugin);
        Ok(voice)
    }

    fn save_state(&mut self, tag: u64) -> Option<Vec<u8>> {
        let plugin = self.instances.get_mut(&tag)?;
        match plugin.save_state() {
            Ok(state) => state,
            Err(e) => {
                tracing::warn!(error = %e, "plugin state not saved");
                None
            }
        }
    }

    fn has_editor(&mut self, tag: u64) -> bool {
        self.instances
            .get_mut(&tag)
            .is_some_and(HostedPlugin::has_editor)
    }

    fn editor_open(&self, tag: u64) -> bool {
        self.instances
            .get(&tag)
            .is_some_and(HostedPlugin::editor_open)
    }

    fn open_editor(&mut self, tag: u64, title: &str) -> Result<(), String> {
        let plugin = self
            .instances
            .get_mut(&tag)
            .ok_or_else(|| "plugin not running".to_string())?;
        plugin.open_editor(title).map_err(|e| e.to_string())
    }

    fn close_editor(&mut self, tag: u64) {
        if let Some(p) = self.instances.get_mut(&tag) {
            p.close_editor();
        }
    }

    fn tick(&mut self) -> Option<std::time::Duration> {
        self.instances
            .values_mut()
            .filter_map(HostedPlugin::tick)
            .min()
    }

    fn params(&mut self, tag: u64) -> Vec<ParamListing> {
        let Some(plugin) = self.instances.get_mut(&tag) else {
            return Vec::new();
        };
        plugin
            .params()
            .into_iter()
            .map(|p| ParamListing {
                id: p.id,
                name: p.name,
                default: ((p.default - p.min) / (p.max - p.min)) as f32,
            })
            .collect()
    }

    fn retire(&mut self, voice: PluginVoice) {
        let tag = voice.tag();
        if let Some(mut plugin) = self.instances.remove(&tag) {
            plugin.deactivate(voice.into_processor());
        }
    }
}
