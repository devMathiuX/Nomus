//! Customizable keyboard shortcuts: the keymap, its text format, the dispatcher that runs
//! bound actions, and the "Keyboard shortcuts" editor window. Also the other per-user
//! preferences the app saves next to the keymap (theme, reduce motion).
//!
//! Every command-palette [`Action`] can be bound. The keymap is saved as plain text, one
//! `action = shortcut` line per binding (`redo = Cmd+Shift+Z`). An action written with
//! nothing after `=` is deliberately unbound; an action missing from the file keeps its
//! default, so actions added in later versions get their shortcuts.

use std::fmt::Write as _;

use egui::{Key, KeyboardShortcut, Modifiers, RichText, Ui, vec2};

use super::command_palette::{ACTIONS, Action};
use super::{Shell, Tab};
use crate::theme::{self, Palette};

/// Actions and their shortcuts. An action may have several (Redo has two by default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Keymap {
    /// Sorted so shortcuts with more modifiers come first: `Cmd+Shift+Z` must be tried
    /// before `Cmd+Z`, which egui also matches while Shift is held.
    bindings: Vec<(Action, KeyboardShortcut)>,
}

const fn sc(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(modifiers, key)
}

const CMD: Modifiers = Modifiers::COMMAND;
const CMD_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

/// The shipped shortcuts.
const DEFAULTS: &[(Action, KeyboardShortcut)] = &[
    (Action::PlayStop, sc(Modifiers::NONE, Key::Space)),
    (Action::ToggleRecord, sc(Modifiers::NONE, Key::R)),
    (Action::ToggleMetronome, sc(Modifiers::NONE, Key::M)),
    (Action::Undo, sc(CMD, Key::Z)),
    (Action::Redo, sc(CMD_SHIFT, Key::Z)),
    (Action::Redo, sc(CMD, Key::Y)),
    (Action::ShowTab(Tab::Playlist), sc(Modifiers::NONE, Key::F5)),
    (
        Action::ShowTab(Tab::ChannelRack),
        sc(Modifiers::NONE, Key::F6),
    ),
    (
        Action::ShowTab(Tab::PianoRoll),
        sc(Modifiers::NONE, Key::F7),
    ),
    (Action::ShowTab(Tab::Mixer), sc(Modifiers::NONE, Key::F9)),
    (Action::ToggleBrowser, sc(CMD, Key::B)),
    (Action::New, sc(CMD, Key::N)),
    (Action::Open, sc(CMD, Key::O)),
    (Action::Save, sc(CMD, Key::S)),
    (Action::SaveAs, sc(CMD_SHIFT, Key::S)),
    (Action::Export, sc(CMD, Key::R)),
];

fn modifier_count(m: Modifiers) -> u8 {
    u8::from(m.command || m.ctrl || m.mac_cmd) + u8::from(m.shift) + u8::from(m.alt)
}

/// Writes a shortcut in the keymap file format (`Cmd+Shift+Z`). `Cmd` is the platform
/// command key: Ctrl on Windows and Linux, ⌘ on macOS.
pub(super) fn shortcut_text(s: KeyboardShortcut) -> String {
    let mut out = String::new();
    for (on, name) in [
        (
            s.modifiers.command || s.modifiers.ctrl || s.modifiers.mac_cmd,
            "Cmd",
        ),
        (s.modifiers.shift, "Shift"),
        (s.modifiers.alt, "Alt"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(s.logical_key.name());
    out
}

/// Parses [`shortcut_text`] output. The last `+`-separated part is the key, so `Cmd++`
/// is Cmd with the plus key.
pub(super) fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let text = text.trim();
    let (mods, key) = match text.rsplit_once('+') {
        Some((m, "")) => (m.strip_suffix('+').unwrap_or(m), "+"),
        Some((m, k)) => (m, k),
        None => ("", text),
    };
    let key = Key::from_name(key.trim())?;
    let mut modifiers = Modifiers::NONE;
    for part in mods.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        modifiers = modifiers.plus(match part.to_ascii_lowercase().as_str() {
            "cmd" | "ctrl" | "command" => Modifiers::COMMAND,
            "shift" => Modifiers::SHIFT,
            "alt" | "option" => Modifiers::ALT,
            _ => return None,
        });
    }
    Some(KeyboardShortcut::new(modifiers, key))
}

impl Default for Keymap {
    fn default() -> Self {
        Self::from_bindings(DEFAULTS.to_vec())
    }
}

impl Keymap {
    fn from_bindings(mut bindings: Vec<(Action, KeyboardShortcut)>) -> Self {
        // Ties keep palette order, so equal keymaps compare equal however they were built.
        let order = |a: &Action| ACTIONS.iter().position(|(_, x)| x == a);
        bindings.sort_by_key(|(a, s)| (std::cmp::Reverse(modifier_count(s.modifiers)), order(a)));
        Self { bindings }
    }

    /// Bindings, most modifiers first.
    pub(super) fn bindings(&self) -> &[(Action, KeyboardShortcut)] {
        &self.bindings
    }

    /// Shortcuts of `action`, in binding order.
    pub(super) fn shortcuts(&self, action: Action) -> impl Iterator<Item = &KeyboardShortcut> {
        self.bindings
            .iter()
            .filter(move |(a, _)| *a == action)
            .map(|(_, s)| s)
    }

    /// Display text of `action`'s first shortcut (empty if unbound).
    pub(super) fn hint(&self, ctx: &egui::Context, action: Action) -> String {
        self.shortcuts(action)
            .next()
            .map(|s| ctx.format_shortcut(s))
            .unwrap_or_default()
    }

    /// Binds `action` to `shortcut` alone. Any other action using the same shortcut
    /// loses it, so one key press never runs two actions.
    pub(super) fn set(&mut self, action: Action, shortcut: KeyboardShortcut) {
        let mut b = std::mem::take(&mut self.bindings);
        b.retain(|(a, s)| *a != action && *s != shortcut);
        b.push((action, shortcut));
        *self = Self::from_bindings(b);
    }

    /// Removes every shortcut of `action`.
    pub(super) fn clear(&mut self, action: Action) {
        self.bindings.retain(|(a, _)| *a != action);
    }

    /// The keymap file text: every action, bound or not, in palette order.
    pub(super) fn to_text(&self) -> String {
        let mut out = String::from("# Nomus keyboard shortcuts\n");
        for (_, action) in ACTIONS {
            let keys: Vec<String> = self.shortcuts(*action).map(|s| shortcut_text(*s)).collect();
            if keys.is_empty() {
                let _ = writeln!(out, "{} =", action.id());
            }
            for k in keys {
                let _ = writeln!(out, "{} = {k}", action.id());
            }
        }
        out
    }

    /// Reads [`to_text`](Self::to_text) output. Unknown actions and unreadable shortcuts
    /// are skipped; actions the text does not mention keep their defaults.
    pub(super) fn from_text(text: &str) -> Self {
        let mut mentioned: Vec<Action> = Vec::new();
        let mut bindings = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('#') {
                continue;
            }
            let Some((id, keys)) = line.split_once('=') else {
                continue;
            };
            let Some(action) = Action::from_id(id.trim()) else {
                continue;
            };
            if !mentioned.contains(&action) {
                mentioned.push(action);
            }
            if let Some(s) = parse_shortcut(keys).filter(|_| !keys.trim().is_empty()) {
                bindings.push((action, s));
            }
        }
        for (a, s) in DEFAULTS {
            if !mentioned.contains(a) {
                bindings.push((*a, *s));
            }
        }
        Self::from_bindings(bindings)
    }
}

/// State of the shortcut editor.
#[derive(Debug, Default)]
pub(super) struct KeysState {
    pub(super) open: bool,
    /// Action waiting for its new key press.
    capturing: Option<Action>,
    /// The keymap changed since the app last saved it.
    pub(super) changed: bool,
    /// Theme or reduce-motion changed since the app last saved them.
    pub(super) settings_changed: bool,
}

impl KeysState {
    /// Whether the editor is waiting for a key press (shortcuts are not dispatched then).
    pub(super) fn capturing(&self) -> bool {
        self.capturing.is_some()
    }
}

/// Whether `key` is a modifier on its own (pressed while building a combination).
fn is_modifier(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

/// The first key press of this frame as a shortcut (`Cmd`, `Shift` and `Alt` only).
fn pressed_shortcut(ui: &Ui) -> Option<KeyboardShortcut> {
    ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if !is_modifier(*key) => {
                let mut m = Modifiers::NONE;
                if modifiers.command || modifiers.ctrl || modifiers.mac_cmd {
                    m = m.plus(Modifiers::COMMAND);
                }
                if modifiers.shift {
                    m = m.plus(Modifiers::SHIFT);
                }
                if modifiers.alt {
                    m = m.plus(Modifiers::ALT);
                }
                Some(KeyboardShortcut::new(m, *key))
            }
            _ => None,
        })
    })
}

impl Shell {
    /// Runs the actions whose shortcuts were pressed this frame. Shortcuts without `Cmd`
    /// wait while a text field has focus, so typing never triggers them.
    pub(super) fn handle_shortcuts(&mut self, ui: &mut Ui) {
        if self.keys.capturing() {
            return;
        }
        let typing = ui.ctx().egui_wants_keyboard_input();
        let mut run = None;
        ui.input_mut(|i| {
            for (action, s) in self.keymap.bindings() {
                let plain = !(s.modifiers.command || s.modifiers.ctrl || s.modifiers.mac_cmd);
                if plain && typing {
                    continue;
                }
                if i.consume_shortcut(s) {
                    run = Some(*action);
                    break;
                }
            }
        });
        if let Some(action) = run {
            self.run_action(ui, action);
        }
    }

    /// Keymap text for the app to save, when it changed since the last call.
    pub fn take_keymap_change(&mut self) -> Option<String> {
        std::mem::take(&mut self.keys.changed).then(|| self.keymap.to_text())
    }

    /// Replaces the keymap with one saved by [`take_keymap_change`](Self::take_keymap_change).
    pub fn load_keymap(&mut self, text: &str) {
        self.keymap = Keymap::from_text(text);
    }

    /// Switches between Nomus Paper (`light`) and Nomus Night.
    pub(super) fn set_light_theme(&mut self, ctx: &egui::Context, light: bool) {
        self.palette = if light {
            Palette::PAPER
        } else {
            Palette::NIGHT
        };
        theme::apply(ctx, &self.palette);
        self.keys.settings_changed = true;
    }

    /// Appearance settings for the app to save (`theme = light`, `reduce_motion = true`),
    /// when they changed since the last call.
    pub fn take_settings_change(&mut self) -> Option<String> {
        std::mem::take(&mut self.keys.settings_changed).then(|| {
            format!(
                "theme = {}\nreduce_motion = {}\nlanguage = {}\ntab = {}\ndock = {}\n\
                 dock_height = {:.0}\nbrowser = {}\nfollow = {}\n{}",
                if self.palette.dark { "dark" } else { "light" },
                self.reduce_motion,
                crate::i18n::language().code(),
                self.tab.key(),
                self.dock.map_or("none", super::Tab::key),
                self.dock_h,
                self.browser_open,
                self.follow,
                self.browser_settings()
            )
        })
    }

    /// Restores settings saved by [`take_settings_change`](Self::take_settings_change).
    /// With nothing saved (`None`), the theme follows the system's light or dark mode.
    pub fn load_settings(&mut self, ctx: &egui::Context, text: Option<&str>) {
        let value = |key: &str| {
            text?.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == key).then(|| v.trim().to_owned())
            })
        };
        let light = match value("theme").as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => ctx.system_theme() == Some(egui::Theme::Light),
        };
        self.reduce_motion = value("reduce_motion").as_deref() == Some("true");
        let language = value("language")
            .and_then(|v| crate::i18n::Language::from_code(&v))
            .unwrap_or_else(crate::i18n::Language::system);
        crate::i18n::set_language(language);
        if let Some(tab) = value("tab").and_then(|v| super::Tab::from_key(&v)) {
            self.tab = tab;
        }
        if let Some(dock) = value("dock") {
            self.dock = super::Tab::from_key(&dock);
        }
        if let Some(h) = value("dock_height").and_then(|v| v.parse::<f32>().ok()) {
            self.dock_h = h.clamp(120.0, 2000.0);
        }
        if let Some(open) = value("browser") {
            self.browser_open = open != "false";
        }
        if let Some(follow) = value("follow") {
            self.follow = follow != "false";
        }
        self.load_browser_settings(text.unwrap_or_default());
        if light == self.palette.dark {
            self.set_light_theme(ctx, light);
        }
        self.keys.settings_changed = false;
    }

    /// The "Keyboard shortcuts" window.
    pub(super) fn shortcuts_window(&mut self, ui: &mut Ui) {
        if !self.keys.open {
            self.keys.capturing = None;
            return;
        }
        let p = self.palette;
        if let Some(action) = self.keys.capturing
            && let Some(s) = pressed_shortcut(ui)
        {
            ui.input_mut(|i| i.consume_shortcut(&s));
            match s.logical_key {
                Key::Escape if s.modifiers.is_none() => {}
                Key::Backspace | Key::Delete if s.modifiers.is_none() => {
                    self.keymap.clear(action);
                    self.keys.changed = true;
                }
                _ => {
                    self.keymap.set(action, s);
                    self.keys.changed = true;
                }
            }
            self.keys.capturing = None;
        }
        let mut open = true;
        let mut reset = false;
        egui::Window::new(crate::i18n::tr("Keyboard shortcuts"))
            .id(egui::Id::unique("shortcuts_window"))
            .default_pos(ui.ctx().content_rect().center() - vec2(210.0, 260.0))
            .open(&mut open)
            .collapsible(false)
            .default_size(vec2(420.0, 480.0))
            .show(ui.ctx(), |ui| {
                ui.label(
                    RichText::new(crate::i18n::tr(
                        "Click a shortcut, then press the new keys. Esc cancels, \
                         Backspace removes it.",
                    ))
                    .size(11.0)
                    .color(p.text_muted),
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(400.0)
                    .show(ui, |ui| {
                        egui::Grid::new("shortcuts")
                            .num_columns(2)
                            .spacing(vec2(16.0, 4.0))
                            .striped(true)
                            .show(ui, |ui| {
                                for (name, action) in ACTIONS {
                                    ui.label(
                                        RichText::new(crate::i18n::tr(name)).color(p.text_primary),
                                    );
                                    let keys: Vec<String> = self
                                        .keymap
                                        .shortcuts(*action)
                                        .map(|s| ui.ctx().format_shortcut(s))
                                        .collect();
                                    let text = if self.keys.capturing == Some(*action) {
                                        RichText::new(crate::i18n::tr("Press keys…"))
                                            .color(p.accent_pulse)
                                    } else if keys.is_empty() {
                                        RichText::new("—").color(p.text_muted)
                                    } else {
                                        RichText::new(keys.join(" / ")).color(p.text_primary)
                                    };
                                    let b = egui::Button::new(text.monospace().size(11.0))
                                        .min_size(vec2(140.0, 20.0));
                                    if ui.add(b).clicked() {
                                        self.keys.capturing = Some(*action);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(6.0);
                if ui.button(crate::i18n::tr("Reset to defaults")).clicked() {
                    reset = true;
                }
            });
        if reset {
            self.keymap = Keymap::default();
            self.keys.changed = true;
            self.keys.capturing = None;
        }
        if !open {
            self.keys.open = false;
            self.keys.capturing = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_round_trip_through_text() {
        for (_, s) in DEFAULTS {
            assert_eq!(parse_shortcut(&shortcut_text(*s)), Some(*s), "{s:?}");
        }
        let plus = KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus);
        assert_eq!(parse_shortcut(&shortcut_text(plus)), Some(plus));
        assert_eq!(parse_shortcut("Hyper+Z"), None);
        assert_eq!(parse_shortcut("Cmd+NoSuchKey"), None);
    }

    #[test]
    fn keymap_text_keeps_changes_and_defaults_for_new_actions() {
        let mut k = Keymap::default();
        // Rebinding a shortcut another action uses moves it.
        k.set(
            Action::ToggleMetronome,
            KeyboardShortcut::new(Modifiers::NONE, Key::R),
        );
        assert_eq!(k.shortcuts(Action::ToggleRecord).count(), 0);
        k.clear(Action::Undo);
        let text = k.to_text();
        assert_eq!(Keymap::from_text(&text), k);
        assert!(text.contains("undo =\n"), "cleared actions are written");

        // An action missing from the file keeps its default.
        let without_save: String =
            text.lines()
                .filter(|l| !l.starts_with("save ="))
                .fold(String::new(), |mut acc, l| {
                    acc.push_str(l);
                    acc.push('\n');
                    acc
                });
        let loaded = Keymap::from_text(&without_save);
        assert_eq!(
            loaded.shortcuts(Action::Save).copied().collect::<Vec<_>>(),
            vec![KeyboardShortcut::new(Modifiers::COMMAND, Key::S)]
        );
    }

    #[test]
    fn more_modifiers_are_tried_first() {
        let k = Keymap::default();
        let redo = k
            .bindings()
            .iter()
            .position(|(a, s)| *a == Action::Redo && s.modifiers.shift)
            .unwrap();
        let undo = k
            .bindings()
            .iter()
            .position(|(a, _)| *a == Action::Undo)
            .unwrap();
        assert!(redo < undo);
    }

    #[test]
    fn appearance_settings_round_trip() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::new(), None);
        shell.set_light_theme(&ctx, true);
        shell.reduce_motion = true;
        let text = shell.take_settings_change().expect("changed");
        assert!(shell.take_settings_change().is_none(), "taken once");

        let mut other = Shell::new(&ctx, nomus_core::Project::new(), None);
        other.load_settings(&ctx, Some(&text));
        assert!(!other.palette.dark && other.reduce_motion);
        assert!(
            other.take_settings_change().is_none(),
            "loading is not a change"
        );
        other.load_settings(&ctx, Some("theme = dark\n"));
        assert!(other.palette.dark && !other.reduce_motion);
    }
}
