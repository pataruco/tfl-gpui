//! Paints the Tube network (lines and stations) into a canvas.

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

/// Diameter of a station dot, a little bigger than a line so it reads as a stop.
const STATION_DIAMETER: f32 = 5.0;

/// Outline width of a station dot.
const STATION_BORDER: f32 = 1.0;

/// Colours that depend on light or dark mode.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Window background behind the map.
    pub background: Hsla,
    /// Halo under each line.
    pub casing: Hsla,
    /// Station dot fill.
    pub station_fill: Hsla,
    /// Station dot outline.
    pub station_border: Hsla,
    /// Outline of a train dot: contrasts with the background so dots on dark lines show.
    pub train_border: Hsla,
    /// Status bar background.
    pub status_background: Hsla,
    /// Status bar text.
    pub status_text: Hsla,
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
            casing: rgb(0x00FF_FFFF).into(),
            station_fill: rgb(0x00FF_FFFF).into(),
            station_border: rgb(0x001A_1A1A).into(),
            train_border: rgb(0x001A_1A1A).into(),
            status_background: rgb(0x00FF_FFFF).into(),
            status_text: rgb(0x0040_4040).into(),
        }
    }

    /// Dark mode: a near-black background with light halos so the black Northern line shows.
    #[must_use]
    pub fn dark() -> Self {
        Self {
            background: rgb(0x001E_1F22).into(),
            casing: rgb(0x00C8_C8C8).into(),
            station_fill: rgb(0x00FF_FFFF).into(),
            station_border: rgb(0x001A_1A1A).into(),
            train_border: rgb(0x00FF_FFFF).into(),
            status_background: rgb(0x002B_2D31).into(),
            status_text: rgb(0x00C8_C8C8).into(),
        }
    }
}

/// Paints every line, then every station, for `viewport` inside `bounds`.
pub fn paint(
    geometry: &Geometry,
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let origin = bounds.origin;
    let network = geometry.network();

    // Halos first, then all the coloured lines, so no halo is drawn on top of a line.
    for line in Line::ALL {
        let width = LINE_WIDTH + 2.0 * CASING_WIDTH;
        if let Some(path) = line_path(geometry, line, viewport, origin, width) {
            window.paint_path(path, theme.casing);
        }
    }
    for line in Line::ALL {
        if let Some(path) = line_path(geometry, line, viewport, origin, LINE_WIDTH) {
            window.paint_path(path, rgb(line.colour()));
        }
    }

    let diameter = px(STATION_DIAMETER);
    for station in network.stations() {
        let centre = to_point(origin, viewport.to_screen(station.pos));
        window.paint_quad(
            fill(
                Bounds::centered_at(centre, size(diameter, diameter)),
                theme.station_fill,
            )
            .corner_radii(diameter / 2.0)
            .border_widths(px(STATION_BORDER))
            .border_color(theme.station_border),
        );
    }
}

/// Builds one stroked path holding every edge of `line`: GPUI does CPU work per path each
/// frame, so 11 long paths are much cheaper than ~380 short ones. Each edge uses its copy
/// simplified for the current zoom, so a zoomed-out map doesn't stroke thousands of hidden points.
fn line_path(
    geometry: &Geometry,
    line: Line,
    viewport: &Viewport,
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
    let edges = geometry.network().edges().iter().enumerate();
    for (index, _) in edges.filter(|(_, edge)| edge.line == line) {
        let mut points = geometry
            .edge_path(index, viewport.zoom)
            .iter()
            .map(|ll| to_point(origin, viewport.to_screen(*ll)));
        let Some(first) = points.next() else { continue };
        builder.move_to(first);
        for p in points {
            builder.line_to(p);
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
