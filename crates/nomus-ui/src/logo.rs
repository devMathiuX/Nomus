//! The Nomus monogram: painting, the signature step animation, and the window icon.

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, pos2, vec2};

use crate::mark_geometry::{CELLS, GRID, LEFT_BAR, RADIUS, RIGHT_BAR, UnitRect};
use crate::theme::Palette;

/// How many diagonal cells are lit for a given transport position.
///
/// The signature motion lights the four cells in sequence, one per beat, then starts over.
/// Returns 4 (fully lit, static) when stopped or when reduce-motion is on.
pub fn lit_cells(playing: bool, beat_position: f64, reduce_motion: bool) -> u8 {
    if !playing || reduce_motion || !beat_position.is_finite() || beat_position < 0.0 {
        return 4;
    }
    (beat_position.floor() as u64 % 4) as u8 + 1
}

fn to_rect(r: UnitRect, origin: Pos2, scale: f32) -> Rect {
    Rect::from_min_size(origin + vec2(r[0], r[1]) * scale, vec2(r[2], r[3]) * scale)
}

/// Paints the mark into `rect` (fitted, centred) with `lit` of the four cells lit.
pub fn paint_mark(painter: &Painter, rect: Rect, palette: &Palette, lit: u8) {
    let scale = rect.width().min(rect.height()) / GRID;
    let origin = rect.center() - vec2(GRID, GRID) * scale * 0.5;
    let radius = CornerRadius::same((RADIUS * scale).round().clamp(0.0, 255.0) as u8);
    for bar in [LEFT_BAR, RIGHT_BAR] {
        painter.rect_filled(to_rect(bar, origin, scale), radius, palette.text_primary);
    }
    for (i, cell) in CELLS.iter().enumerate() {
        let color = if (i as u8) < lit {
            palette.accent_pulse
        } else {
            palette.bg_raised
        };
        painter.rect_filled(to_rect(*cell, origin, scale), radius, color);
    }
}

/// Signed distance from `p` to a rounded rectangle (negative inside).
fn rounded_rect_sdf(p: (f32, f32), r: UnitRect, radius: f32) -> f32 {
    let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
    let (hx, hy) = (r[2] * 0.5 - radius, r[3] * 0.5 - radius);
    let (dx, dy) = ((p.0 - cx).abs() - hx, (p.1 - cy).abs() - hy);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// Rasterises the app icon (mark on a rounded `bg.base` tile) as straight RGBA8.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let p = Palette::NIGHT;
    let s = size as f32;
    let unit = s / GRID;
    // The tile spans the full grid; the mark is inset to 70 % of it.
    let inset = 0.15 * GRID;
    let k = 0.7;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let blend = |dst: [f32; 3], src: Color32, a: f32| {
        [
            dst[0] + (f32::from(src.r()) - dst[0]) * a,
            dst[1] + (f32::from(src.g()) - dst[1]) * a,
            dst[2] + (f32::from(src.b()) - dst[2]) * a,
        ]
    };
    for y in 0..size {
        for x in 0..size {
            // Pixel centre in grid units.
            let g = ((x as f32 + 0.5) / unit, (y as f32 + 0.5) / unit);
            let aa = |d: f32| (0.5 - d * unit).clamp(0.0, 1.0);
            let tile_a = aa(rounded_rect_sdf(g, [0.0, 0.0, GRID, GRID], GRID * 0.22));
            let mut rgb = [
                f32::from(p.bg_base.r()),
                f32::from(p.bg_base.g()),
                f32::from(p.bg_base.b()),
            ];
            let m = ((g.0 - inset) / k, (g.1 - inset) / k);
            for bar in [LEFT_BAR, RIGHT_BAR] {
                rgb = blend(
                    rgb,
                    p.text_primary,
                    aa(rounded_rect_sdf(m, bar, RADIUS) * k),
                );
            }
            for cell in CELLS {
                rgb = blend(
                    rgb,
                    p.accent_pulse,
                    aa(rounded_rect_sdf(m, cell, RADIUS) * k),
                );
            }
            out.extend([
                rgb[0] as u8,
                rgb[1] as u8,
                rgb[2] as u8,
                (tile_a * 255.0) as u8,
            ]);
        }
    }
    out
}

/// Draws the mark as an interactive-free widget of `size` points.
pub fn mark(ui: &mut egui::Ui, size: f32, palette: &Palette, lit: u8) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    paint_mark(ui.painter(), rect, palette, lit);
    response
}

/// Paints the lockup (mark + "nomus" wordmark with the accent pulse dot) at `origin`.
pub fn paint_lockup(painter: &Painter, origin: Pos2, height: f32, palette: &Palette, lit: u8) {
    let mark = Rect::from_min_size(origin, vec2(height, height));
    paint_mark(painter, mark, palette, lit);
    let font = egui::FontId::new(
        height * 0.9,
        egui::FontFamily::Name(crate::theme::BOLD.into()),
    );
    let x = mark.right() + height * 0.35;
    let y = mark.center().y;
    let n = painter.text(
        pos2(x, y),
        egui::Align2::LEFT_CENTER,
        "n",
        font.clone(),
        palette.text_primary,
    );
    // The "o" becomes a filled circle in the accent colour: the pulse dot.
    let o_r = height * 0.24;
    let o_c = pos2(n.right() + o_r + height * 0.04, y + height * 0.1);
    painter.circle_filled(o_c, o_r, palette.accent_pulse);
    painter.text(
        pos2(o_c.x + o_r + height * 0.04, y),
        egui::Align2::LEFT_CENTER,
        "mus",
        font,
        palette.text_primary,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_cycles_one_cell_per_beat() {
        let lit: Vec<u8> = (0..9)
            .map(|b| lit_cells(true, f64::from(b) + 0.5, false))
            .collect();
        assert_eq!(lit, [1, 2, 3, 4, 1, 2, 3, 4, 1]);
        assert_eq!(lit_cells(false, 1.5, false), 4);
        assert_eq!(lit_cells(true, 1.5, true), 4);
        assert_eq!(lit_cells(true, f64::NAN, false), 4);
    }

    #[test]
    fn geometry_fits_grid_with_gaps() {
        for r in CELLS.iter().chain([&LEFT_BAR, &RIGHT_BAR]) {
            assert!(r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= GRID && r[1] + r[3] <= GRID);
        }
        // 1-unit gaps between consecutive cells vertically, and between bars and cells.
        for w in CELLS.windows(2) {
            assert!((w[1][1] - (w[0][1] + w[0][3]) - 1.0).abs() < 1e-6);
        }
        assert!((CELLS[0][0] - (LEFT_BAR[0] + LEFT_BAR[2]) - 1.0).abs() < 1e-6);
        assert!((RIGHT_BAR[0] - (CELLS[3][0] + CELLS[3][2]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn icon_has_expected_size_and_transparent_corner() {
        let px = icon_rgba(32);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert_eq!(px[3], 0, "top-left corner is outside the rounded tile");
        let c = (16 * 32 + 16) * 4;
        assert_eq!(px[c + 3], 255);
    }
}
