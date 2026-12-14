//! Paints a dot for every train at where its motion puts it right now.

use gpui::{Bounds, Pixels, Window, fill, px, rgb, size};
use jiff::Timestamp;
use tube_core::{Geometry, Viewport};

use crate::map_view::MovingTrain;
use crate::network_layer::{Theme, to_point};

/// Diameter of a train dot: clearly bigger than a station capsule's width (6.5 px) and the line
/// width (3 px), so trains stand out on top of both.
const TRAIN_DIAMETER: f32 = 10.0;

/// Outline width of a train dot.
const TRAIN_BORDER: f32 = 1.5;

/// Paints every placed train at its position at `now`, filled with its line's colour.
pub fn paint(
    geometry: &Geometry,
    trains: &[MovingTrain],
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    now: Timestamp,
    window: &mut Window,
) {
    let diameter = px(TRAIN_DIAMETER);
    for moving in trains {
        let Some(motion) = &moving.motion else {
            continue;
        };
        let Some(point) = geometry.position(&motion.position_at(now), viewport) else {
            continue;
        };
        let centre = to_point(bounds.origin, point);
        window.paint_quad(
            fill(
                Bounds::centered_at(centre, size(diameter, diameter)),
                rgb(moving.train.line.colour()),
            )
            .corner_radii(diameter / 2.0)
            .border_widths(px(TRAIN_BORDER))
            .border_color(theme.train_border),
        );
    }
}
