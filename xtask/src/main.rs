//! Nomus build tasks.
//!
//! ```text
//! cargo xtask brand          # regenerate SVG logos and raster app icons in assets/brand/
//! cargo xtask bench-compare  # fail if any criterion benchmark regressed by more than 10 %
//! ```

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

#[path = "../../crates/nomus-ui/src/mark_geometry.rs"]
mod mark_geometry;
use mark_geometry::{CELLS, GRID, LEFT_BAR, RADIUS, RIGHT_BAR, UnitRect};

const BG_BASE: &str = "#0E0F13";
const TEXT_PRIMARY: &str = "#E8EAF0";
const ACCENT_PULSE: &str = "#3DFFB5";

fn main() -> Result<()> {
    let task = std::env::args().nth(1).unwrap_or_default();
    match task.as_str() {
        "brand" => brand(),
        "bench-compare" => bench_compare(0.10),
        _ => bail!("usage: cargo xtask <brand|bench-compare>"),
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

/// Colours for one rendering of the mark/wordmark.
#[derive(Clone, Copy)]
struct Ink {
    bars: &'static str,
    cells: &'static str,
    text: &'static str,
    dot: &'static str,
}

const COLOR: Ink = Ink {
    bars: TEXT_PRIMARY,
    cells: ACCENT_PULSE,
    text: TEXT_PRIMARY,
    dot: ACCENT_PULSE,
};
const MONO_DARK: Ink = Ink {
    bars: TEXT_PRIMARY,
    cells: TEXT_PRIMARY,
    text: TEXT_PRIMARY,
    dot: TEXT_PRIMARY,
};
const ON_LIGHT: Ink = Ink {
    bars: BG_BASE,
    cells: ACCENT_PULSE,
    text: BG_BASE,
    dot: ACCENT_PULSE,
};
const MONO_LIGHT: Ink = Ink {
    bars: BG_BASE,
    cells: BG_BASE,
    text: BG_BASE,
    dot: BG_BASE,
};

fn rect(out: &mut String, r: UnitRect, fill: &str, k: f32, dx: f32, dy: f32) {
    let _ = writeln!(
        out,
        r#"  <rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"/>"#,
        dx + r[0] * k,
        dy + r[1] * k,
        r[2] * k,
        r[3] * k,
        RADIUS * k
    );
}

fn mark_shapes(out: &mut String, ink: Ink, k: f32, dx: f32, dy: f32) {
    for bar in [LEFT_BAR, RIGHT_BAR] {
        rect(out, bar, ink.bars, k, dx, dy);
    }
    for cell in CELLS {
        rect(out, cell, ink.cells, k, dx, dy);
    }
}

fn svg(width: f32, height: f32, body: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" width=\"{width}\" height=\"{height}\">\n{body}</svg>\n"
    )
}

/// Turns glyph outlines into an SVG path, flipping y and offsetting to the pen.
struct PathOut {
    d: String,
    scale: f32,
    x: f32,
    baseline: f32,
}

impl PathOut {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.scale, self.baseline - y * self.scale)
    }
}

impl skrifa::outline::OutlinePen for PathOut {
    fn move_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.p(x, y);
        let _ = write!(self.d, "M{a:.3} {b:.3}");
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.p(x, y);
        let _ = write!(self.d, "L{a:.3} {b:.3}");
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b) = self.p(x1, y1);
        let (c, d) = self.p(x, y);
        let _ = write!(self.d, "Q{a:.3} {b:.3} {c:.3} {d:.3}");
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b) = self.p(x1, y1);
        let (c, d) = self.p(x2, y2);
        let (e, f) = self.p(x, y);
        let _ = write!(self.d, "C{a:.3} {b:.3} {c:.3} {d:.3} {e:.3} {f:.3}");
    }
    fn close(&mut self) {
        self.d.push('Z');
    }
}

/// Lays out "nomus" in Space Grotesk Bold with −2 % tracking, the "o" replaced by the
/// pulse dot. Returns the SVG body and its advance width. `x_height` is in output units.
fn wordmark(
    font: &skrifa::FontRef<'_>,
    ink: Ink,
    x0: f32,
    baseline: f32,
    x_height: f32,
) -> Result<(String, f32)> {
    use skrifa::MetadataProvider as _;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;

    let loc = LocationRef::default();
    let metrics = font.metrics(Size::unscaled(), loc);
    let face_xh = metrics.x_height.context("font has no x-height")?;
    let scale = x_height / face_xh;
    let em = f32::from(metrics.units_per_em) * scale;
    let tracking = -0.02 * em;
    let glyph_metrics = font.glyph_metrics(Size::unscaled(), loc);
    let outlines = font.outline_glyphs();
    let charmap = font.charmap();
    let mut body = String::new();
    let mut x = x0;
    for ch in "nomus".chars() {
        let gid = charmap.map(ch).context("missing glyph")?;
        let advance = glyph_metrics.advance_width(gid).unwrap_or(0.0) * scale;
        if ch == 'o' {
            let bb = glyph_metrics.bounds(gid).context("no bounds for o")?;
            let cx = x + (bb.x_min + bb.x_max) * 0.5 * scale;
            let r = (bb.x_max - bb.x_min).min(bb.y_max - bb.y_min) * 0.46 * scale;
            let cy = baseline - x_height * 0.5;
            let _ = writeln!(
                body,
                r#"  <circle cx="{cx:.3}" cy="{cy:.3}" r="{r:.3}" fill="{}"/>"#,
                ink.dot
            );
        } else {
            let glyph = outlines.get(gid).context("missing outline")?;
            let mut out = PathOut {
                d: String::new(),
                scale,
                x,
                baseline,
            };
            glyph
                .draw(DrawSettings::unhinted(Size::unscaled(), loc), &mut out)
                .map_err(|e| anyhow::anyhow!("draw {ch}: {e}"))?;
            let _ = writeln!(body, r#"  <path d="{}" fill="{}"/>"#, out.d, ink.text);
        }
        x += advance + tracking;
    }
    Ok((body, x - tracking - x0))
}

fn brand() -> Result<()> {
    let dir = root().join("assets/brand");
    let font = fs::read(dir.join("fonts/SpaceGrotesk-Bold.ttf"))?;
    let face = skrifa::FontRef::new(&font).context("parse Space Grotesk")?;

    let variants = [
        ("", COLOR),
        ("-on-light", ON_LIGHT),
        ("-mono-dark", MONO_DARK),
        ("-mono-light", MONO_LIGHT),
    ];
    // The x-height matches the mark's bar width × 3; baseline sits on the bars' bottom.
    let baseline = LEFT_BAR[1] + LEFT_BAR[3];
    let x_height = 12.0;
    for (suffix, ink) in variants {
        let mut mark = String::new();
        mark_shapes(&mut mark, ink, 1.0, 0.0, 0.0);
        fs::write(
            dir.join(format!("logo-mark{suffix}.svg")),
            svg(GRID, GRID, &mark),
        )?;

        let (word, w) = wordmark(&face, ink, 0.0, baseline, x_height)?;
        fs::write(
            dir.join(format!("logo-wordmark{suffix}.svg")),
            svg(w.ceil(), GRID, &word),
        )?;

        let gap = 7.0;
        let (word, w) = wordmark(&face, ink, GRID + gap, baseline, x_height)?;
        let mut lockup = mark.clone();
        lockup.push_str(&word);
        fs::write(
            dir.join(format!("logo-lockup{suffix}.svg")),
            svg((GRID + gap + w).ceil(), GRID, &lockup),
        )?;
    }

    // App icon: rounded bg.base tile with the colour mark inset to 70 %.
    let mut icon = format!(
        r#"  <rect width="{GRID}" height="{GRID}" rx="{}" fill="{BG_BASE}"/>"#,
        GRID * 0.22
    );
    icon.push('\n');
    let k = 0.7;
    let off = GRID * (1.0 - k) * 0.5;
    mark_shapes(&mut icon, COLOR, k, off, off);
    let icon_svg = svg(GRID, GRID, &icon);
    fs::write(dir.join("icon.svg"), &icon_svg)?;
    rasterize_icons(&dir, &icon_svg)?;
    println!("brand assets written to {}", dir.display());
    Ok(())
}

fn render(svg_text: &str, size: u32) -> Result<resvg::tiny_skia::Pixmap> {
    let tree = resvg::usvg::Tree::from_str(
        svg_text,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).context("pixmap")?;
    let s = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(s, s),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

/// Straight (non-premultiplied) RGBA from a tiny-skia pixmap.
fn straight_rgba(p: &resvg::tiny_skia::Pixmap) -> Vec<u8> {
    p.pixels()
        .iter()
        .flat_map(|c| {
            let c = c.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn rasterize_icons(dir: &Path, icon_svg: &str) -> Result<()> {
    let icons = dir.join("icons");
    for size in [16u32, 24, 32, 48, 64, 128, 256, 512] {
        let path = icons.join(format!("hicolor/{size}x{size}/apps"));
        fs::create_dir_all(&path)?;
        render(icon_svg, size)?.save_png(path.join("nomus.png"))?;
    }

    let mut ico = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16u32, 24, 32, 48, 64, 128, 256] {
        let img =
            ico::IconImage::from_rgba_data(size, size, straight_rgba(&render(icon_svg, size)?));
        // Windows expects bitmaps at the small sizes and PNG only at 256 px.
        ico.add_entry(if size < 256 {
            ico::IconDirEntry::encode_as_bmp(&img)?
        } else {
            ico::IconDirEntry::encode_as_png(&img)?
        });
    }
    ico.write(fs::File::create(icons.join("nomus.ico"))?)?;

    let mut family = icns::IconFamily::new();
    for size in [16u32, 32, 64, 128, 256, 512, 1024] {
        let img = icns::Image::from_data(
            icns::PixelFormat::RGBA,
            size,
            size,
            straight_rgba(&render(icon_svg, size)?),
        )?;
        family.add_icon(&img)?;
    }
    family.write(fs::File::create(icons.join("nomus.icns"))?)?;
    Ok(())
}

/// Reads criterion's `change/estimates.json` files (written when a run is compared with
/// `--baseline`) and fails if any mean time grew by more than `limit` (0.10 = 10 %).
fn bench_compare(limit: f64) -> Result<()> {
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root().join("target"), PathBuf::from);
    let dir = target.join("criterion");
    let mut regressions = Vec::new();
    let mut seen = 0;
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.ends_with("change/estimates.json") {
                let json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
                let change = json["mean"]["point_estimate"]
                    .as_f64()
                    .context("mean estimate")?;
                let name = path
                    .parent()
                    .and_then(Path::parent)
                    .and_then(|p| p.strip_prefix(&dir).ok())
                    .map_or_else(|| path.display().to_string(), |p| p.display().to_string());
                println!("{name}: {:+.1} %", change * 100.0);
                seen += 1;
                if change > limit {
                    regressions.push(name);
                }
            }
        }
    }
    if seen == 0 {
        println!("no baseline comparison found (first run?); nothing to compare");
    }
    if !regressions.is_empty() {
        bail!(
            "benchmarks regressed by more than {:.0} %: {}",
            limit * 100.0,
            regressions.join(", ")
        );
    }
    Ok(())
}
