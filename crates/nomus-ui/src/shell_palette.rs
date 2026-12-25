//! The command palette (`Ctrl/Cmd+K`): every main action, found by typing part of its
//! name.

use egui::{Key, KeyboardShortcut, Modifiers, RichText, Ui, vec2};

use super::{FileRequest, Shell, Tab};

const OPEN_PALETTE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::K);

/// Most results shown at once.
const MAX_RESULTS: usize = 12;

/// An action the palette can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    PlayStop,
    ToggleRecord,
    ToggleMetronome,
    PatternMode,
    SongMode,
    Undo,
    Redo,
    ShowTab(Tab),
    ToggleBrowser,
    New,
    Open,
    Save,
    SaveAs,
    Export,
    ExportMidi,
    ImportMidi,
    NewVariation,
    Shortcuts,
    ScanPlugins,
    ToggleTheme,
    ToggleReduceMotion,
    CheckUpdates,
    About,
}

impl Action {
    /// Stable name used in the keymap file.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::PlayStop => "play_stop",
            Self::ToggleRecord => "record_arm",
            Self::ToggleMetronome => "metronome",
            Self::PatternMode => "pattern_mode",
            Self::SongMode => "song_mode",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::ShowTab(Tab::ChannelRack) => "show_channel_rack",
            Self::ShowTab(Tab::PianoRoll) => "show_piano_roll",
            Self::ShowTab(Tab::Playlist) => "show_playlist",
            Self::ShowTab(Tab::Mixer) => "show_mixer",
            Self::ToggleBrowser => "toggle_browser",
            Self::New => "new",
            Self::Open => "open",
            Self::Save => "save",
            Self::SaveAs => "save_as",
            Self::Export => "export_audio",
            Self::ExportMidi => "export_midi",
            Self::ImportMidi => "import_midi",
            Self::NewVariation => "new_variation",
            Self::Shortcuts => "keyboard_shortcuts",
            Self::ScanPlugins => "scan_plugins",
            Self::ToggleTheme => "toggle_theme",
            Self::ToggleReduceMotion => "reduce_motion",
            Self::CheckUpdates => "check_updates",
            Self::About => "about",
        }
    }

    /// The action named `id` (see [`id`](Self::id)).
    pub(super) fn from_id(id: &str) -> Option<Self> {
        ACTIONS.iter().map(|(_, a)| *a).find(|a| a.id() == id)
    }
}

/// Name and action of every palette entry, in display order. Shortcut hints come from
/// the keymap.
pub(super) const ACTIONS: &[(&str, Action)] = &[
    ("Play / Stop", Action::PlayStop),
    ("Record arm", Action::ToggleRecord),
    ("Metronome on/off", Action::ToggleMetronome),
    ("Pattern mode", Action::PatternMode),
    ("Song mode", Action::SongMode),
    ("Undo", Action::Undo),
    ("Redo", Action::Redo),
    ("Show Channel Rack", Action::ShowTab(Tab::ChannelRack)),
    ("Show Piano Roll", Action::ShowTab(Tab::PianoRoll)),
    ("Show Playlist", Action::ShowTab(Tab::Playlist)),
    ("Show Mixer", Action::ShowTab(Tab::Mixer)),
    ("Show/hide browser", Action::ToggleBrowser),
    ("New project", Action::New),
    ("Open project…", Action::Open),
    ("Save project", Action::Save),
    ("Save project as…", Action::SaveAs),
    ("Export audio…", Action::Export),
    ("Export pattern as MIDI…", Action::ExportMidi),
    ("Import MIDI…", Action::ImportMidi),
    ("New pattern variation", Action::NewVariation),
    ("Keyboard shortcuts…", Action::Shortcuts),
    ("Scan for plugins", Action::ScanPlugins),
    ("Toggle light/dark theme", Action::ToggleTheme),
    ("Reduce motion on/off", Action::ToggleReduceMotion),
    ("Check for updates", Action::CheckUpdates),
    ("About Nomus", Action::About),
];

/// Palette state.
#[derive(Debug, Default)]
pub(super) struct PaletteState {
    open: bool,
    query: String,
    selected: usize,
}

/// Scores how well `query` matches `name`: `None` when the query's characters do not all
/// appear in order (case-insensitive). Higher is better: matches at word starts and
/// consecutive matches count more, and a name starting with the query wins.
pub(super) fn score(name: &str, query: &str) -> Option<i32> {
    let query: Vec<char> = query.trim().to_lowercase().chars().collect();
    if query.is_empty() {
        return Some(0);
    }
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let mut score = 0;
    let mut qi = 0;
    let mut prev: Option<usize> = None;
    for (i, c) in name.iter().enumerate() {
        if qi < query.len() && *c == query[qi] {
            let word_start = i == 0 || !name[i - 1].is_alphanumeric();
            score += 1 + if word_start { 4 } else { 0 };
            if prev.is_some_and(|p| p + 1 == i) {
                score += 3;
            }
            prev = Some(i);
            qi += 1;
        }
    }
    if qi < query.len() {
        return None;
    }
    if name.starts_with(&query) {
        score += 10;
    }
    Some(score)
}

/// Entries matching `query`, best first (ties keep display order).
fn matches(query: &str) -> Vec<(&'static str, Action)> {
    let mut found: Vec<(i32, usize)> = ACTIONS
        .iter()
        .enumerate()
        .filter_map(|(i, (name, _))| {
            score(crate::i18n::tr(name), query)
                .max(score(name, query))
                .map(|s| (s, i))
        })
        .collect();
    found.sort_by_key(|&(s, i)| (std::cmp::Reverse(s), i));
    found
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, i)| ACTIONS[i])
        .collect()
}

impl Shell {
    /// Whether the palette is open (it then takes the keyboard).
    pub(super) fn palette_state_open(&self) -> bool {
        self.palette_state.open
    }

    pub(super) fn close_palette(&mut self) {
        self.palette_state.open = false;
    }

    /// Opens or closes the palette on `Ctrl/Cmd+K`.
    pub(super) fn handle_palette_shortcut(&mut self, ui: &mut Ui) {
        if ui.input_mut(|i| i.consume_shortcut(&OPEN_PALETTE)) {
            self.palette_state.open = !self.palette_state.open;
            self.palette_state.query.clear();
            self.palette_state.selected = 0;
        }
    }

    /// Draws the palette when open and runs the chosen action.
    pub(super) fn command_palette(&mut self, ui: &mut Ui) {
        if !self.palette_state.open {
            return;
        }
        let p = self.palette;
        let found: Vec<(&'static str, String, Action)> = matches(&self.palette_state.query)
            .into_iter()
            .map(|(name, action)| (name, self.keymap.hint(ui.ctx(), action), action))
            .collect();
        let (up, down, enter, escape) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        let state = &mut self.palette_state;
        if down {
            state.selected = (state.selected + 1).min(found.len().saturating_sub(1));
        }
        if up {
            state.selected = state.selected.saturating_sub(1);
        }
        state.selected = state.selected.min(found.len().saturating_sub(1));
        let mut run = enter
            .then(|| found.get(state.selected).map(|f| f.2))
            .flatten();
        let mut close = escape;
        let screen = ui.ctx().content_rect();
        let area = egui::Area::new(egui::Id::unique("command_palette"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(screen.center().x - 220.0, screen.top() + 80.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(p.bg_surface)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(440.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut state.query)
                                .hint_text(crate::i18n::tr("Type a command…"))
                                .desired_width(f32::INFINITY),
                        );
                        edit.request_focus();
                        if edit.changed() {
                            state.selected = 0;
                        }
                        ui.add_space(4.0);
                        if found.is_empty() {
                            ui.label(
                                RichText::new(crate::i18n::tr("No matching command"))
                                    .color(p.text_muted),
                            );
                        }
                        for (i, (name, keys, action)) in found.iter().enumerate() {
                            let selected = i == state.selected;
                            let r = ui.add(
                                egui::Button::selectable(
                                    selected,
                                    RichText::new(crate::i18n::tr(name)).color(p.text_primary),
                                )
                                .shortcut_text(
                                    RichText::new(keys.as_str())
                                        .monospace()
                                        .size(11.0)
                                        .color(p.text_muted),
                                )
                                .min_size(vec2(ui.available_width(), 24.0)),
                            );
                            if r.clicked() {
                                run = Some(*action);
                            }
                            if r.hovered() {
                                state.selected = i;
                            }
                        }
                    });
            });
        if area.response.clicked_elsewhere() {
            close = true;
        }
        if let Some(action) = run {
            close = true;
            self.run_action(ui, action);
        }
        if close {
            self.palette_state.open = false;
        }
    }

    pub(super) fn run_action(&mut self, ui: &mut Ui, action: Action) {
        let now = ui.input(|i| i.time);
        match action {
            Action::PlayStop => self.toggle_play(now),
            Action::ToggleRecord => self.toggle_record(),
            Action::ToggleMetronome => self.toggle_metronome(),
            Action::PatternMode => self.set_song_mode(false),
            Action::SongMode => self.set_song_mode(true),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::ShowTab(t) => self.tab = t,
            Action::ToggleBrowser => self.browser_open = !self.browser_open,
            Action::New => self.files.request = Some(FileRequest::New),
            Action::Open => self.files.request = Some(FileRequest::Open),
            Action::Save => self.files.request = Some(FileRequest::Save),
            Action::SaveAs => self.files.request = Some(FileRequest::SaveAs),
            Action::Export => self.open_export(),
            Action::ExportMidi => self.export_midi(),
            Action::ImportMidi => self.files.request = Some(FileRequest::ImportMidi),
            Action::NewVariation => self.add_variation(),
            Action::Shortcuts => self.keys.open = true,
            Action::ScanPlugins => {
                self.scan_plugins();
                self.plugins.showing = true;
                self.browser_open = true;
            }
            Action::ToggleTheme => self.set_light_theme(ui.ctx(), self.palette.dark),
            Action::ToggleReduceMotion => {
                self.reduce_motion = !self.reduce_motion;
                self.keys.settings_changed = true;
            }
            Action::CheckUpdates => self.update_check_requested = true,
            Action::About => self.about_open = true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_scores_prefer_word_starts_and_prefixes() {
        assert!(score("Save project", "xyz").is_none());
        assert!(score("Save project", "sp").is_some());
        assert!(score("Save project", "sv").is_some(), "subsequence");
        assert!(score("Save project", "SAVE") > score("Save project as…", "proj"));
        assert_eq!(matches("save")[0].1, Action::Save);
        assert_eq!(matches("mixer")[0].1, Action::ShowTab(Tab::Mixer));
        for (_, a) in ACTIONS {
            assert_eq!(Action::from_id(a.id()), Some(*a), "ids are unique");
        }
        assert_eq!(matches("").len(), MAX_RESULTS);
        assert!(matches("qqqq").is_empty());
    }
}
