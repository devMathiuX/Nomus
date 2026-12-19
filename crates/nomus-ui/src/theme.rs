//! The Nomus visual identity as code: colour tokens, fonts and egui style.

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Theme};

/// Space Grotesk Regular (SIL OFL 1.1), subset to Latin + Latin Extended-A.
pub static FONT_UI: &[u8] = include_bytes!("../../../assets/brand/fonts/SpaceGrotesk-Regular.ttf");
/// Space Grotesk Bold (SIL OFL 1.1).
pub static FONT_UI_BOLD: &[u8] =
    include_bytes!("../../../assets/brand/fonts/SpaceGrotesk-Bold.ttf");
/// `JetBrains Mono` Regular (SIL OFL 1.1), used for numbers, time and values.
pub static FONT_MONO: &[u8] =
    include_bytes!("../../../assets/brand/fonts/JetBrainsMono-Regular.ttf");

/// Name of the bold UI font family.
pub const BOLD: &str = "bold";

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The colour tokens of a Nomus theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Whether this is a dark theme.
    pub dark: bool,
    /// `bg.base`: window background.
    pub bg_base: Color32,
    /// `bg.surface`: panels.
    pub bg_surface: Color32,
    /// `bg.raised`: buttons, cells (off).
    pub bg_raised: Color32,
    /// `line.subtle`: grid lines, borders.
    pub line_subtle: Color32,
    /// `text.primary`: main text.
    pub text_primary: Color32,
    /// `text.muted`: labels.
    pub text_muted: Color32,
    /// `bg.deep`: wells below the base, such as the clock capsule and waveform previews.
    pub bg_deep: Color32,
    /// `accent.pulse`: the one UI accent (lit steps, selected tools, active states).
    pub accent_pulse: Color32,
    /// `accent.ion`: a lighter tone of the accent (audio clips, selections, MIDI notes).
    pub accent_ion: Color32,
    /// `state.play`: reserved for playback: the play button and the playhead.
    pub state_play: Color32,
    /// `brand.pulse`: the logo's green, kept whatever the interface accent is.
    pub brand: Color32,
    /// `state.warn`: warnings, near-clip meters.
    pub state_warn: Color32,
    /// `state.clip`: clipping, errors, record arm.
    pub state_clip: Color32,
    /// Text drawn on top of `accent.pulse` fills.
    pub on_accent: Color32,
}

impl Palette {
    /// "Nomus Night", the default dark theme: three cool, dark surface levels, one violet
    /// accent, emerald only for playback and red only for recording.
    pub const NIGHT: Self = Self {
        dark: true,
        bg_base: hex(0x0C0F1B),
        bg_surface: hex(0x121626),
        bg_raised: hex(0x1A1F33),
        line_subtle: hex(0x272D47),
        text_primary: hex(0xE5E7EB),
        text_muted: hex(0x8B93A7),
        bg_deep: hex(0x090B12),
        accent_pulse: hex(0x6F5CE8),
        accent_ion: hex(0x9D8CFF),
        state_play: hex(0x10B981),
        brand: hex(0x3DFFB5),
        state_warn: hex(0xFFC24D),
        state_clip: hex(0xEF4444),
        on_accent: hex(0xFFFFFF),
    };

    /// "Nomus Paper", the light theme derived from the same tokens.
    pub const PAPER: Self = Self {
        dark: false,
        bg_base: hex(0xF3F4F7),
        bg_surface: hex(0xFFFFFF),
        bg_raised: hex(0xE6E8EE),
        line_subtle: hex(0xD2D6DF),
        text_primary: hex(0x14161C),
        text_muted: hex(0x585E6D),
        bg_deep: hex(0xE9EBF0),
        accent_pulse: hex(0x5B47D6),
        accent_ion: hex(0x6A4BEF),
        state_play: hex(0x059669),
        brand: hex(0x007A55),
        state_warn: hex(0xB07400),
        state_clip: hex(0xD42A3F),
        on_accent: hex(0xFFFFFF),
    };
}

/// Relative luminance per WCAG 2.x.
fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio between two colours (1.0 ..= 21.0).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Installs the embedded Nomus fonts. Call once at startup.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    for (name, bytes) in [("ui", FONT_UI), (BOLD, FONT_UI_BOLD), ("mono", FONT_MONO)] {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    fonts
        .families
        .insert(FontFamily::Proportional, vec!["ui".into(), "mono".into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec!["mono".into(), "ui".into()]);
    fonts.families.insert(
        FontFamily::Name(BOLD.into()),
        vec![BOLD.into(), "ui".into()],
    );
    ctx.set_fonts(fonts);
}

/// Applies `palette` to egui's visuals and spacing.
pub fn apply(ctx: &egui::Context, palette: &Palette) {
    let p = *palette;
    ctx.set_theme(if p.dark { Theme::Dark } else { Theme::Light });
    ctx.all_styles_mut(move |style| {
        let v = &mut style.visuals;
        v.dark_mode = p.dark;
        v.override_text_color = None;
        v.panel_fill = p.bg_surface;
        v.window_fill = p.bg_surface;
        v.window_stroke = Stroke::new(1.0, p.line_subtle);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = egui::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if p.dark { 140 } else { 40 }),
        };
        v.popup_shadow = egui::Shadow::NONE;
        v.extreme_bg_color = p.bg_base;
        v.faint_bg_color = p.bg_raised;
        v.hyperlink_color = p.accent_pulse;
        v.warn_fg_color = p.state_warn;
        v.error_fg_color = p.state_clip;
        v.selection.bg_fill = p.accent_ion.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, p.text_primary);
        v.slider_trailing_fill = true;

        let radius = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = p.bg_surface;
        w.noninteractive.weak_bg_fill = p.bg_surface;
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.line_subtle);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.text_muted);
        w.noninteractive.corner_radius = radius;
        for (state, fill, fg) in [
            (&mut w.inactive, p.bg_raised, p.text_primary),
            (&mut w.hovered, p.line_subtle, p.text_primary),
            (&mut w.active, p.line_subtle, p.accent_pulse),
            (&mut w.open, p.bg_raised, p.text_primary),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, fg);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }

        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        // Short, never decorative motion (≤ 120 ms).
        style.animation_time = 0.1;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_meets_wcag_aa() {
        for p in [Palette::NIGHT, Palette::PAPER] {
            for bg in [p.bg_base, p.bg_surface, p.bg_raised] {
                assert!(contrast_ratio(p.text_primary, bg) >= 4.5, "{p:?} primary");
                assert!(
                    contrast_ratio(p.text_muted, bg) >= 4.5,
                    "{p:?} muted on {bg:?}"
                );
            }
            assert!(
                contrast_ratio(p.on_accent, p.accent_pulse) >= 4.5,
                "{p:?} on accent"
            );
        }
    }

    #[test]
    fn night_matches_brand_hex() {
        assert_eq!(
            Palette::NIGHT.accent_pulse,
            Color32::from_rgb(0x6F, 0x5C, 0xE8)
        );
        assert_eq!(Palette::NIGHT.bg_base, Color32::from_rgb(0x0C, 0x0F, 0x1B));
    }
}
