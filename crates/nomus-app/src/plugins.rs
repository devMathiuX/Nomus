//! The plugin backend (CLAP and VST3) behind the UI's plugin browser and plugin
//! channels.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use nomus_plugins::vst3::{self, Vst3Plugin};
use nomus_plugins::{
    HostedPlugin, ParamInfo, PluginEntry, PluginInfo, PluginKind, PluginProcessor,
};
use nomus_ui::{ParamListing, PluginBackend, PluginListing, PluginVoice};

/// A running plugin instance of either format.
enum Instance {
    Clap(HostedPlugin),
    Vst3(Vst3Plugin),
}

impl Instance {
    fn save_state(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Clap(p) => p.save_state().map_err(|e| e.to_string()),
            Self::Vst3(p) => p.save_state().map_err(|e| e.to_string()),
        }
    }

    fn has_editor(&mut self) -> bool {
        match self {
            Self::Clap(p) => p.has_editor(),
            Self::Vst3(p) => p.has_editor(),
        }
    }

    fn editor_open(&self) -> bool {
        match self {
            Self::Clap(p) => p.editor_open(),
            Self::Vst3(p) => p.editor_open(),
        }
    }

    fn open_editor(&mut self, title: &str) -> Result<(), String> {
        match self {
            Self::Clap(p) => p.open_editor(title).map_err(|e| e.to_string()),
            Self::Vst3(p) => p.open_editor(title).map_err(|e| e.to_string()),
        }
    }

    fn close_editor(&mut self) {
        match self {
            Self::Clap(p) => p.close_editor(),
            Self::Vst3(p) => p.close_editor(),
        }
    }

    fn tick(&mut self) -> Option<Duration> {
        match self {
            Self::Clap(p) => p.tick(),
            Self::Vst3(p) => p.tick(),
        }
    }

    /// Activates the instance and wraps its audio-thread half for the engine.
    fn activate(&mut self, tag: u64, sample_rate: f32) -> Result<PluginVoice, String> {
        let sample_rate = f64::from(sample_rate);
        let processor: PluginProcessor = match self {
            Self::Clap(p) => p.activate(sample_rate).map_err(|e| e.to_string())?.into(),
            Self::Vst3(p) => p.activate(sample_rate).map_err(|e| e.to_string())?.into(),
        };
        let latency = match self {
            Self::Clap(p) => p.latency(),
            Self::Vst3(p) => p.latency(),
        };
        if latency > 0 {
            tracing::info!(latency, "plugin with latency");
        }
        let params = self.params().into_iter().map(|p| (p.id, p.min, p.max));
        Ok(PluginVoice::new(processor, tag)
            .with_params(params)
            .with_latency(latency))
    }

    fn deactivate(&mut self, processor: PluginProcessor) {
        match (self, processor) {
            (Self::Clap(p), processor) => p.deactivate(processor),
            (Self::Vst3(p), PluginProcessor::Vst3(processor)) => p.deactivate(processor),
            _ => {}
        }
    }

    fn restart_requested(&self) -> bool {
        match self {
            Self::Clap(p) => p.restart_requested(),
            Self::Vst3(p) => p.restart_requested(),
        }
    }

    fn params(&mut self) -> Vec<ParamInfo> {
        match self {
            Self::Clap(p) => p.params(),
            Self::Vst3(p) => p.params(),
        }
    }
}

/// Scans, loads and instantiates CLAP and VST3 plugins.
#[derive(Default)]
pub struct ClapBackend {
    /// Bundle of every plugin id found by the last scan.
    known: HashMap<String, PathBuf>,
    scanned: bool,
    /// Loaded CLAP bundles, kept loaded for the session.
    entries: HashMap<PathBuf, PluginEntry>,
    /// Loaded VST3 modules, kept loaded for the session.
    modules: HashMap<PathBuf, vst3::Module>,
    /// Live instances by the tag of their engine voice.
    instances: HashMap<u64, Instance>,
    next_tag: u64,
    /// File that remembers the last scan's plugins.
    list_path: Option<PathBuf>,
}

/// One line per plugin: kind, id, name, vendor and bundle path, separated by tabs.
fn list_line(l: &PluginListing, bundle: &Path) -> Option<String> {
    let kind = match (l.instrument, l.effect) {
        (true, _) => "instrument",
        (_, true) => "effect",
        _ => "other",
    };
    let fields = [kind, &l.id, &l.name, &l.vendor, bundle.to_str()?];
    // A name with a tab or line break would not read back: that plugin needs a rescan.
    let clean = fields.iter().all(|f| !f.contains(['\t', '\n', '\r']));
    clean.then(|| fields.join("\t"))
}

fn parse_list_line(line: &str) -> Option<(PluginListing, PathBuf)> {
    let [kind, id, name, vendor, bundle] = line.split('\t').collect::<Vec<_>>()[..] else {
        return None;
    };
    let listing = PluginListing {
        id: id.to_owned(),
        name: name.to_owned(),
        vendor: vendor.to_owned(),
        instrument: kind == "instrument",
        effect: kind == "effect",
    };
    Some((listing, PathBuf::from(bundle)))
}

impl ClapBackend {
    /// A backend that remembers its scans in `list_path`.
    pub fn new(list_path: Option<PathBuf>) -> Self {
        Self {
            list_path,
            ..Self::default()
        }
    }

    fn remember(&self, list: &[PluginListing]) {
        let Some(path) = &self.list_path else {
            return;
        };
        let lines: Vec<String> = list
            .iter()
            .filter_map(|l| list_line(l, self.known.get(&l.id)?))
            .collect();
        if let Err(e) = std::fs::write(path, lines.join("\n")) {
            tracing::warn!(error = %e, "could not save the plugin list");
        }
    }

    fn module(&mut self, bundle: &PathBuf) -> Result<vst3::Module, String> {
        if let Some(m) = self.modules.get(bundle) {
            return Ok(m.clone());
        }
        // SAFETY: the bundle sits in a standard VST3 folder, where the user installed it
        // to be run by hosts; loading it is what they asked for by using the plugin.
        let module = unsafe { vst3::Module::load(bundle) }.map_err(|e| e.to_string())?;
        self.modules.insert(bundle.clone(), module.clone());
        Ok(module)
    }

    fn listing(info: PluginInfo) -> PluginListing {
        PluginListing {
            instrument: info.kind == PluginKind::Instrument,
            effect: info.kind == PluginKind::Effect,
            id: info.id,
            name: info.name,
            vendor: info.vendor,
        }
    }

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
                out.push(Self::listing(info));
            }
        }
        let clap_names: HashSet<String> = out.iter().map(|l| l.name.to_lowercase()).collect();
        for bundle in vst3::find_bundles(&vst3::search_paths()) {
            let module = match self.module(&bundle) {
                Ok(m) => m,
                Err(e) => {
                    tracing::warn!(bundle = %bundle.display(), error = %e, "skipping bundle");
                    continue;
                }
            };
            for info in module.describe(&bundle) {
                self.known.insert(info.id.clone(), bundle.clone());
                let mut listing = Self::listing(info);
                // Many plugins ship as both CLAP and VST3: tell the two apart.
                if clap_names.contains(&listing.name.to_lowercase()) {
                    listing.name.push_str(" (VST3)");
                }
                out.push(listing);
            }
        }
        out.sort_by_key(|l| l.name.to_lowercase());
        self.scanned = true;
        self.remember(&out);
        tracing::info!(
            plugins = out.len(),
            ms = started.elapsed().as_millis(),
            "plugin scan finished"
        );
        out
    }

    fn remembered(&mut self) -> Option<Vec<PluginListing>> {
        let text = std::fs::read_to_string(self.list_path.as_ref()?).ok()?;
        let mut out = Vec::new();
        for (listing, bundle) in text.lines().filter_map(parse_list_line) {
            // Uninstalled since then.
            if bundle.exists() {
                self.known.insert(listing.id.clone(), bundle);
                out.push(listing);
            }
        }
        (!out.is_empty()).then_some(out)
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
        let tag = self.next_tag;
        let mut instance = if vst3::is_vst3_id(id) {
            let module = self.module(&bundle)?;
            let mut plugin = Vst3Plugin::new(module, id).map_err(|e| e.to_string())?;
            if let Some(state) = state
                && let Err(e) = plugin.load_state(state)
            {
                // Keep the plugin with its defaults rather than losing the channel.
                tracing::warn!(plugin = %id, error = %e, "saved plugin state not restored");
            }
            Instance::Vst3(plugin)
        } else {
            let entry = self.entry(&bundle)?;
            let mut plugin = HostedPlugin::new(entry, id).map_err(|e| e.to_string())?;
            if let Some(state) = state
                && let Err(e) = plugin.load_state(state)
            {
                // Keep the plugin with its defaults rather than losing the channel.
                tracing::warn!(plugin = %id, error = %e, "saved plugin state not restored");
            }
            Instance::Clap(plugin)
        };
        let voice = instance.activate(tag, sample_rate)?;
        self.next_tag += 1;
        self.instances.insert(tag, instance);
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
            .is_some_and(Instance::has_editor)
    }

    fn editor_open(&self, tag: u64) -> bool {
        self.instances.get(&tag).is_some_and(Instance::editor_open)
    }

    fn open_editor(&mut self, tag: u64, title: &str) -> Result<(), String> {
        let plugin = self
            .instances
            .get_mut(&tag)
            .ok_or_else(|| "plugin not running".to_string())?;
        plugin.open_editor(title)
    }

    fn close_editor(&mut self, tag: u64) {
        if let Some(p) = self.instances.get_mut(&tag) {
            p.close_editor();
        }
    }

    fn tick(&mut self) -> Option<std::time::Duration> {
        self.instances.values_mut().filter_map(Instance::tick).min()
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
        if let Some(mut instance) = self.instances.remove(&voice.tag()) {
            instance.deactivate(voice.into_processor());
        }
    }

    fn restart_requests(&mut self) -> Vec<u64> {
        self.instances
            .iter()
            .filter(|(_, i)| i.restart_requested())
            .map(|(tag, _)| *tag)
            .collect()
    }

    fn reactivate(&mut self, voice: PluginVoice, sample_rate: f32) -> Result<PluginVoice, String> {
        let tag = voice.tag();
        let instance = self
            .instances
            .get_mut(&tag)
            .ok_or_else(|| "plugin not running".to_string())?;
        instance.deactivate(voice.into_processor());
        instance.activate(tag, sample_rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_list_lines_round_trip() {
        let mut l = PluginListing {
            id: "vst3:0123".into(),
            name: "Auto-Tune Pro".into(),
            vendor: String::new(),
            instrument: false,
            effect: true,
        };
        let bundle = Path::new("/plugins/Auto-Tune Pro.vst3");
        let line = list_line(&l, bundle).unwrap();
        assert_eq!(
            parse_list_line(&line),
            Some((l.clone(), bundle.to_path_buf()))
        );
        l.name = "Broken\tname".into();
        assert_eq!(list_line(&l, bundle), None);
        assert_eq!(parse_list_line("effect\tid"), None);
    }
}
