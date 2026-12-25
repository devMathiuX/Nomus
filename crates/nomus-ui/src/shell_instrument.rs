//! Adding channels and the per-channel instrument editor.

use std::path::Path;

use egui::{RichText, Ui, vec2};
use nomus_core::{
    Channel, ChannelId, Command, DrumVoice, Instrument, Oscillator, SynthParams, Waveform,
};

use super::Shell;
use super::plugins::plugin_format;
use crate::widgets::{self, KnobEdit};

/// Live-edit state of a synth parameter knob.
enum Change {
    None,
    Preview(SynthParams),
    Commit { from: SynthParams, to: SynthParams },
}

impl Shell {
    pub(super) fn add_channel_menu(&mut self, ui: &mut Ui) {
        let mut add = None;
        let mut add_sample = None;
        ui.menu_button(crate::i18n::tr("+ Add channel"), |ui| {
            let options: [(&str, Instrument); 4] = [
                ("Kick", Instrument::Drum(DrumVoice::Kick)),
                ("Snare", Instrument::Drum(DrumVoice::Snare)),
                ("Hat", Instrument::Drum(DrumVoice::Hat)),
                ("Synth", Instrument::Synth(SynthParams::default())),
            ];
            for (name, instrument) in options {
                if ui.button(name).clicked() {
                    add = Some((name, instrument));
                    ui.close();
                }
            }
            let selected = self.selected_sample().map(Path::to_path_buf);
            if ui
                .add_enabled(
                    selected.is_some(),
                    egui::Button::new(crate::i18n::tr("Sampler (selected file)")),
                )
                .on_disabled_hover_text(crate::i18n::tr("Select a sample in the browser first"))
                .clicked()
            {
                add_sample = selected;
                ui.close();
            }
        });
        if let Some(path) = add_sample {
            self.add_sampler_channel(&path);
        }
        if let Some((name, instrument)) = add {
            let channel = Channel::new(ChannelId(self.project.next_id), name, instrument);
            let index = self.project.channels.len();
            self.edit(Command::AddChannel {
                index,
                channel,
                rows: Vec::new(),
                notes: Vec::new(),
            });
        }
    }

    /// The instrument editor window for [`Shell::editing`].
    pub(super) fn instrument_window(&mut self, ui: &mut Ui) {
        let Some(id) = self.editing else { return };
        let Some(channel) = self.project.channel(id).cloned() else {
            self.editing = None;
            return;
        };
        let p = self.palette;
        let mut open = true;
        let mut change = Change::None;
        let selected = self.selected_sample().map(Path::to_path_buf);
        let mut replace_sample = None;
        let sample_info = match &channel.instrument {
            Instrument::Sampler { path } => {
                let resolved = self.resolve_sample_path(path);
                self.sample(&resolved).map(|s| (s.seconds(), s.sample_rate))
            }
            _ => None,
        };
        egui::Window::new(format!("{} — instrument", channel.name))
            .id(egui::Id::unique(("instrument", id.0)))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(ui.ctx().content_rect().center() - vec2(180.0, 120.0))
            .show(ui.ctx(), |ui| match channel.instrument {
                Instrument::Synth(params) => change = synth_editor(ui, &p, params),
                Instrument::Drum(voice) => {
                    ui.label(
                        RichText::new(format!("Built-in drum synth: {voice:?}"))
                            .color(p.text_muted),
                    );
                }
                Instrument::Sampler { ref path } => {
                    let name = Path::new(path)
                        .file_name()
                        .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                    ui.label(RichText::new(name).color(p.text_primary).strong())
                        .on_hover_text(path);
                    match sample_info {
                        Some((secs, rate)) => ui.label(
                            RichText::new(format!("{secs:.2} s · {rate} Hz · one-shot"))
                                .color(p.text_muted),
                        ),
                        None => ui.label(
                            RichText::new(crate::i18n::tr("File missing or unreadable"))
                                .color(p.state_warn),
                        ),
                    };
                    let can_replace = selected.is_some();
                    if ui
                        .add_enabled(
                            can_replace,
                            egui::Button::new(crate::i18n::tr("Use file selected in browser")),
                        )
                        .clicked()
                    {
                        replace_sample.clone_from(&selected);
                    }
                }
                Instrument::Plugin {
                    id: ref plugin_id,
                    ref name,
                    ..
                } => {
                    ui.label(RichText::new(name).color(p.text_primary).strong());
                    ui.label(
                        RichText::new(format!("{} plugin · {plugin_id}", plugin_format(plugin_id)))
                            .color(p.text_muted),
                    );
                    ui.add_space(4.0);
                    let title = format!("{} — {name}", channel.name);
                    self.plugin_editor_controls(ui, id, &title);
                }
            });
        let set = |params| Command::SetInstrument {
            channel: id,
            instrument: Instrument::Synth(params),
        };
        match change {
            Change::Preview(params) => {
                let _ = set(params).apply(&mut self.project);
                self.plan_dirty = true;
            }
            Change::Commit { from, to } => {
                let _ = set(from).apply(&mut self.project);
                self.edit(set(to));
            }
            Change::None => {}
        }
        if let Some(file) = replace_sample {
            self.edit(Command::SetInstrument {
                channel: id,
                instrument: Instrument::Sampler {
                    path: file.to_string_lossy().into_owned(),
                },
            });
        }
        if !open {
            self.editing = None;
        }
    }
}

/// A synth parameter edited by a knob.
struct Param {
    label: &'static str,
    get: fn(&SynthParams) -> f32,
    set: fn(&mut SynthParams, f32),
    lo: f32,
    hi: f32,
    display: fn(f32) -> String,
}

fn percent(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

fn millis(v: f32) -> String {
    format!("{:.0} ms", v * 1000.0)
}

fn cents(v: f32) -> String {
    format!("{v:+.0} ct")
}

/// Cutoff is edited on a logarithmic scale (0..1 maps to 20 Hz..20 kHz).
fn cutoff_from_norm(t: f32) -> f32 {
    20.0 * 10f32.powf(t * 3.0)
}

fn cutoff_to_norm(hz: f32) -> f32 {
    (hz.max(20.0) / 20.0).log10() / 3.0
}

const OSC_PARAMS: [[Param; 2]; 2] = [
    [
        Param {
            label: "DETUNE",
            get: |s| s.osc1.detune,
            set: |s, v| s.osc1.detune = v,
            lo: -100.0,
            hi: 100.0,
            display: cents,
        },
        Param {
            label: "LEVEL",
            get: |s| s.osc1.level,
            set: |s, v| s.osc1.level = v,
            lo: 0.0,
            hi: 1.0,
            display: percent,
        },
    ],
    [
        Param {
            label: "DETUNE",
            get: |s| s.osc2.detune,
            set: |s, v| s.osc2.detune = v,
            lo: -100.0,
            hi: 100.0,
            display: cents,
        },
        Param {
            label: "LEVEL",
            get: |s| s.osc2.level,
            set: |s, v| s.osc2.level = v,
            lo: 0.0,
            hi: 1.0,
            display: percent,
        },
    ],
];

const SHAPE_PARAMS: [Param; 6] = [
    Param {
        label: "CUTOFF",
        get: |s| cutoff_to_norm(s.cutoff),
        set: |s, v| s.cutoff = cutoff_from_norm(v),
        lo: 0.0,
        hi: 1.0,
        display: |v| format!("{:.0} Hz", cutoff_from_norm(v)),
    },
    Param {
        label: "RESO",
        get: |s| s.resonance,
        set: |s, v| s.resonance = v,
        lo: 0.0,
        hi: 1.0,
        display: percent,
    },
    Param {
        label: "ATTACK",
        get: |s| s.attack,
        set: |s, v| s.attack = v,
        lo: 0.0,
        hi: 2.0,
        display: millis,
    },
    Param {
        label: "DECAY",
        get: |s| s.decay,
        set: |s, v| s.decay = v,
        lo: 0.0,
        hi: 2.0,
        display: millis,
    },
    Param {
        label: "SUSTAIN",
        get: |s| s.sustain,
        set: |s, v| s.sustain = v,
        lo: 0.0,
        hi: 1.0,
        display: percent,
    },
    Param {
        label: "RELEASE",
        get: |s| s.release,
        set: |s, v| s.release = v,
        lo: 0.0,
        hi: 4.0,
        display: millis,
    },
];

fn wave_combo(ui: &mut Ui, id: &str, osc: &mut Oscillator) -> bool {
    let before = osc.wave;
    egui::ComboBox::from_id_salt(id)
        .width(84.0)
        .selected_text(format!("{:?}", osc.wave))
        .show_ui(ui, |ui| {
            for w in [
                Waveform::Saw,
                Waveform::Square,
                Waveform::Triangle,
                Waveform::Sine,
            ] {
                ui.selectable_value(&mut osc.wave, w, format!("{w:?}"));
            }
        });
    osc.wave != before
}

/// A labelled knob for `param`; returns the resulting change to `params`.
fn param_knob(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    param: &Param,
    params: SynthParams,
) -> Change {
    let mut change = Change::None;
    ui.vertical(|ui| {
        ui.set_width(56.0);
        let value = (param.get)(&params);
        let default = (param.get)(&SynthParams::default());
        let (r, edit) = widgets::knob(ui, p, value, param.lo..=param.hi, default, 30.0);
        r.on_hover_text(format!(
            "{}: {}  (double-click = default)",
            param.label,
            (param.display)(value)
        ));
        ui.label(RichText::new(param.label).size(10.0).color(p.text_muted));
        let with = |v: f32| {
            let mut q = params;
            (param.set)(&mut q, v);
            q
        };
        change = match edit {
            KnobEdit::Preview(v) => Change::Preview(with(v)),
            KnobEdit::Commit { from, to } => Change::Commit {
                from: with(from),
                to: with(to),
            },
            KnobEdit::None => Change::None,
        };
    });
    change
}

fn synth_editor(ui: &mut Ui, p: &crate::theme::Palette, params: SynthParams) -> Change {
    let mut result = Change::None;
    let mut merge = |c: Change| {
        if !matches!(c, Change::None) {
            result = c;
        }
    };
    for (i, label) in [(0, "OSC 1"), (1, "OSC 2")] {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(11.0).color(p.text_muted));
            let mut next = params;
            let osc = if i == 0 {
                &mut next.osc1
            } else {
                &mut next.osc2
            };
            let wave_changed = wave_combo(ui, &format!("wave{i}"), osc);
            let mut octave = i32::from(osc.octave);
            let oct_changed = ui
                .add(
                    egui::DragValue::new(&mut octave)
                        .range(-3..=3)
                        .prefix("oct "),
                )
                .on_hover_text(crate::i18n::tr("Octave"))
                .changed();
            osc.octave = octave as i8;
            if wave_changed || oct_changed {
                merge(Change::Commit {
                    from: params,
                    to: next,
                });
            }
            for param in &OSC_PARAMS[i] {
                merge(param_knob(ui, p, param, params));
            }
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        for param in &SHAPE_PARAMS {
            merge(param_knob(ui, p, param, params));
        }
    });
    result
}
