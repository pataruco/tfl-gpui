//! Paints a dot for every train at its estimated position.

use gpui::{Bounds, Pixels, Window, fill, px, rgb, size};
use jiff::Timestamp;
use tube_core::{Geometry, NameIndex, Train, Viewport, place};

use crate::network_layer::{Theme, to_point};

/// Diameter of a train dot: clearly bigger than a station dot (5 px) and the line width (3 px),
/// so trains stand out on top of both.
const TRAIN_DIAMETER: f32 = 10.0;

/// Outline width of a train dot.
const TRAIN_BORDER: f32 = 1.5;

/// Paints every train that can be placed at `now`, filled with its line's colour.
#[expect(
    clippy::too_many_arguments,
    reason = "a paint function needs the data, the view, the theme and the window"
)]
pub fn paint(
    geometry: &Geometry,
    names: &NameIndex,
    trains: &[Train],
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    now: Timestamp,
    window: &mut Window,
) {
    let diameter = px(TRAIN_DIAMETER);
    for train in trains {
        let Some(pos) = place(train, geometry.network(), names, now) else {
            continue;
        };
        let Some(point) = geometry.position(&pos, viewport) else {
            continue;
        };
        let centre = to_point(bounds.origin, point);
        window.paint_quad(
            fill(
                Bounds::centered_at(centre, size(diameter, diameter)),
                rgb(train.line.colour()),
            )
            .corner_radii(diameter / 2.0)
            .border_widths(px(TRAIN_BORDER))
            .border_color(theme.train_border),
        );
    }
}
