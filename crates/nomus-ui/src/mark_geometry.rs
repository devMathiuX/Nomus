//! Geometry of the Nomus monogram, shared by the UI painter and the `xtask` SVG generator.
//!
//! The mark is designed on a 24×24 unit grid: two 4-unit bars (the strokes of the "N",
//! read as faders) and four 4×4 step cells descending from top-left to bottom-right with
//! 1-unit gaps, like four lit steps in a pattern. Corners have a 1-unit radius.
//!
//! This file has no dependencies on purpose so it can be `#[path]`-included elsewhere.

/// Size of the design grid in units.
pub const GRID: f32 = 24.0;
/// Corner radius in units.
pub const RADIUS: f32 = 1.0;

/// A rectangle in grid units: `[x, y, width, height]`.
pub type UnitRect = [f32; 4];

/// The left stroke (a tall fader bar).
pub const LEFT_BAR: UnitRect = [0.5, 2.5, 4.0, 19.0];
/// The right stroke.
pub const RIGHT_BAR: UnitRect = [19.5, 2.5, 4.0, 19.0];
/// The four diagonal step cells, in lighting order.
pub const CELLS: [UnitRect; 4] = [
    [5.5, 2.5, 4.0, 4.0],
    [8.5, 7.5, 4.0, 4.0],
    [11.5, 12.5, 4.0, 4.0],
    [14.5, 17.5, 4.0, 4.0],
];
