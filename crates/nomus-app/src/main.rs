//! Nomus: order from noise.
//!
//! The binary wires the core model, UI and (soon) audio engine together.

use anyhow::Result;
use nomus_core::{Command, Project};
use nomus_io::AudioOutput;
use nomus_ui::Shell;

struct NomusApp {
    shell: Shell,
    /// Keeps the audio stream alive; `None` when no output device is available.
    audio: Option<AudioOutput>,
}

impl eframe::App for NomusApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(audio) = &self.audio {
            self.shell.set_dsp_load(audio.load());
        }
        self.shell.ui(ui);
    }
}

/// A short original 4-bar starter beat for the default kit.
fn demo_project() -> Project {
    let mut p = Project::with_default_kit();
    p.name = "First Beat".to_owned();
    let pat = p.patterns[0].id;
    let ids: Vec<_> = p.channels.iter().map(|c| c.id).collect();
    let (kick, snare, hat) = (ids[0], ids[1], ids[2]);
    let mut steps = vec![];
    steps.extend([0u16, 6, 10].map(|i| (kick, i)));
    steps.extend([4u16, 12].map(|i| (snare, i)));
    steps.extend((0..16u16).step_by(2).map(|i| (hat, i)));
    for (ch, i) in steps {
        if let Ok(cmd) = Command::toggle_step(&p, pat, ch, i) {
            let _ = cmd.apply(&mut p);
        }
    }
    p
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nomus=info".into()),
        )
        .init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting Nomus");

    let icon = egui::IconData {
        rgba: nomus_ui::logo::icon_rgba(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Nomus")
            .with_app_id("nomus")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([720.0, 420.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Nomus",
        options,
        Box::new(|cc| {
            let (audio, engine) = match AudioOutput::start() {
                Ok((audio, handle)) => (Some(audio), Some(handle)),
                Err(e) => {
                    tracing::warn!("audio disabled: {e}");
                    (None, None)
                }
            };
            let shell = Shell::new(&cc.egui_ctx, demo_project(), engine);
            Ok(Box::new(NomusApp { shell, audio }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("failed to start the window: {e}"))
}
