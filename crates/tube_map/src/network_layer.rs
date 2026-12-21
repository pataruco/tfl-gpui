//! Paints the Tube network (lines and stations) into a canvas.
//!
//! Lines that share track are drawn side by side as strands, and each station is a capsule
//! spanning the strands of the lines that stop there (M7).

use std::collections::BTreeMap;

use gpui::{
    Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, StrokeOptions, Window,
    fill, point, px, rgb, size,
};
use tube_core::{Geometry, Line, ScreenPx, Viewport};

/// Width of each line's stroke. Wide enough to read the colour at whole-London zoom, narrow
/// enough that parallel lines in central London don't merge into one blob.
const LINE_WIDTH: f32 = 3.0;

/// Extra width of the halo drawn under every line, on each side. The halo keeps the Northern
/// line (black) visible on a dark background and separates lines where they cross.
const CASING_WIDTH: f32 = 1.0;

/// Width of a station capsule's dark outline stroke (rule 14).
const CAPSULE_OUTER: f32 = 6.5;

/// Width of the white stroke drawn on top of the outline (rule 14).
const CAPSULE_INNER: f32 = 4.0;

/// Capsules shorter than this, in pixels, are drawn as round dots: a stroke with no length
/// draws nothing.
const DOT_LENGTH: f64 = 0.01;

/// How much of the dark background is laid over the street tiles in dark mode: OSM's tiles
/// are light, and undimmed they would wash out the light halos and train outlines.
const TILE_DIM_OPACITY: f32 = 0.55;

/// Colours that depend on light or dark mode.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Window background behind the map.
    pub background: Hsla,
    /// Drawn over the street tiles to calm them, or `None` to show them as they are (M11).
    pub tile_dim: Option<Hsla>,
    /// Halo under each line.
    pub casing: Hsla,
    /// Station capsule fill, drawn on top of its outline.
    pub station_fill: Hsla,
    /// Station capsule outline.
    pub station_border: Hsla,
    /// Outline of a train dot: contrasts with the background so dots on dark lines show.
    pub train_border: Hsla,
    /// Status bar background.
    pub status_background: Hsla,
    /// Status bar text.
    pub status_text: Hsla,
    /// Station names. Their box uses `background`, so this contrasts with it.
    pub label_text: Hsla,
    /// Hover tooltip background (M9).
    pub tooltip_background: Hsla,
    /// Hover tooltip outline, and the outline of its line swatches.
    pub tooltip_border: Hsla,
    /// Hover tooltip text.
    pub tooltip_text: Hsla,
    /// Line panel background (M10).
    pub panel_background: Hsla,
    /// Line panel's left edge, and the outline of its swatches and checkboxes.
    pub panel_border: Hsla,
    /// Line panel text: line names and statuses other than Good Service.
    pub panel_text: Hsla,
    /// Line panel secondary text: Good Service, and when the status was fetched.
    pub panel_muted: Hsla,
    /// A line panel row under the pointer.
    pub row_hover: Hsla,
    /// A line panel row while it's pressed.
    pub row_pressed: Hsla,
}

impl Theme {
    /// Picks the light or dark theme to match the window's appearance.
    #[must_use]
    pub fn for_window(window: &gpui::Window) -> Self {
        match window.appearance() {
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark => Self::dark(),
            gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight => Self::light(),
        }
    }

    /// Light mode: a pale land colour close to OpenStreetMap's, white halos.
    #[must_use]
    pub fn light() -> Self {
        Self {
            background: rgb(0x00F2_EFE9).into(),
            tile_dim: None,
            casing: rgb(0x00FF_FFFF).into(),
            station_fill: rgb(0x00FF_FFFF).into(),
            station_border: rgb(0x001A_1A1A).into(),
            train_border: rgb(0x001A_1A1A).into(),
            status_background: rgb(0x00FF_FFFF).into(),
            status_text: rgb(0x0040_4040).into(),
            label_text: rgb(0x001A_1A1A).into(),
            tooltip_background: rgb(0x00FF_FFFF).into(),
            tooltip_border: rgb(0x00C8_C8C8).into(),
            tooltip_text: rgb(0x001A_1A1A).into(),
            panel_background: rgb(0x00FA_FAFA).into(),
            panel_border: rgb(0x00D4_D4D4).into(),
            panel_text: rgb(0x001A_1A1A).into(),
            panel_muted: rgb(0x0066_6666).into(),
            row_hover: rgb(0x00EC_ECEC).into(),
            row_pressed: rgb(0x00DD_DDDD).into(),
        }
    }

    /// Dark mode: a near-black background with light halos so the black Northern line shows.
    #[must_use]
    pub fn dark() -> Self {
        Self {
            background: rgb(0x001E_1F22).into(),
            tile_dim: Some(Hsla::from(rgb(0x001E_1F22)).opacity(TILE_DIM_OPACITY)),
            casing: rgb(0x00C8_C8C8).into(),
            station_fill: rgb(0x00FF_FFFF).into(),
            station_border: rgb(0x001A_1A1A).into(),
            train_border: rgb(0x00FF_FFFF).into(),
            status_background: rgb(0x002B_2D31).into(),
            status_text: rgb(0x00C8_C8C8).into(),
            label_text: rgb(0x00E6_E6E6).into(),
            tooltip_background: rgb(0x002B_2D31).into(),
            tooltip_border: rgb(0x0055_5860).into(),
            tooltip_text: rgb(0x00E6_E6E6).into(),
            panel_background: rgb(0x0025_2629).into(),
            panel_border: rgb(0x0040_4248).into(),
            panel_text: rgb(0x00E6_E6E6).into(),
            panel_muted: rgb(0x009A_9CA0).into(),
            row_hover: rgb(0x0032_3438).into(),
            row_pressed: rgb(0x003C_3E43).into(),
        }
    }
}

/// Paints every line's strands, then every station's capsule, for `viewport` inside `bounds`.
pub fn paint(
    geometry: &Geometry,
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let origin = bounds.origin;

    // Each (corridor, line) strand once, grouped by line: GPUI tessellates every path on the
    // CPU each frame, so one path per line is much cheaper than one per strand.
    let mut by_line: BTreeMap<Line, Vec<Vec<ScreenPx>>> = BTreeMap::new();
    for (line, strand) in geometry.strands(viewport) {
        by_line.entry(line).or_default().push(strand);
    }

    // Halos first, then all the coloured lines, so no halo is drawn on top of a line.
    for strands in by_line.values() {
        if let Some(path) = stroke(strands, origin, LINE_WIDTH + 2.0 * CASING_WIDTH) {
            window.paint_path(path, theme.casing);
        }
    }
    for (line, strands) in &by_line {
        if let Some(path) = stroke(strands, origin, LINE_WIDTH) {
            window.paint_path(path, rgb(line.colour()));
        }
    }

    // Capsules on top: every dark outline, then every white fill, so a neighbouring station's
    // outline never covers a fill.
    let mut capsules = Vec::new();
    let mut dots = Vec::new();
    for station in geometry.network().stations() {
        let Some((from, to)) = geometry.capsule(&station.id, viewport) else {
            continue;
        };
        if (to.x - from.x).hypot(to.y - from.y) < DOT_LENGTH {
            dots.push(to_point(origin, from));
        } else {
            capsules.push([from, to]);
        }
    }
    for (width, colour) in [
        (CAPSULE_OUTER, theme.station_border),
        (CAPSULE_INNER, theme.station_fill),
    ] {
        if let Some(path) = stroke(&capsules, origin, width) {
            window.paint_path(path, colour);
        }
        let diameter = px(width);
        for &centre in &dots {
            window.paint_quad(
                fill(
                    Bounds::centered_at(centre, size(diameter, diameter)),
                    colour,
                )
                .corner_radii(diameter / 2.0),
            );
        }
    }
}

/// Builds one stroked path holding every polyline in `polylines` (map pixels, placed inside the
/// canvas at `origin`), with round joins and caps. Polylines with fewer than two points draw
/// nothing. Returns `None` if there's nothing to stroke.
fn stroke<P: AsRef<[ScreenPx]>>(
    polylines: &[P],
    origin: Point<Pixels>,
    width: f32,
) -> Option<gpui::Path> {
    let options = StrokeOptions {
        line_width: width,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    };
    let mut builder = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(options));
    let mut any = false;
    for polyline in polylines {
        let polyline = polyline.as_ref();
        let Some((&first, rest)) = polyline.split_first() else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        builder.move_to(to_point(origin, first));
        for &p in rest {
            builder.line_to(to_point(origin, p));
        }
        any = true;
    }
    if !any {
        return None;
    }
    builder.build().ok()
}

/// Converts map pixels to a GPUI point inside the canvas.
#[expect(
    clippy::cast_possible_truncation,
    reason = "screen coordinates are a few thousand pixels at most, well within f32"
)]
pub(crate) fn to_point(origin: Point<Pixels>, p: ScreenPx) -> Point<Pixels> {
    origin + point(px(p.x as f32), px(p.y as f32))
}
