//! Paints a dot for every train at where its motion puts it right now.

use gpui::{Bounds, Pixels, Window, fill, px, rgb, size};
use jiff::Timestamp;
use tube_core::{Geometry, ScreenPx, Viewport};

use crate::map_view::MovingTrain;
use crate::network_layer::{Theme, to_point};

/// Diameter of a train dot: clearly bigger than a station capsule's width (6.5 px) and the line
/// width (3 px), so trains stand out on top of both.
const TRAIN_DIAMETER: f32 = 10.0;

/// Outline width of a train dot.
const TRAIN_BORDER: f32 = 1.5;

/// Where every placed train is on screen for one frame: worked out once in `MapView::render`,
/// then both painted and hit-tested (M9), so no train's position is computed twice.
#[derive(Debug, Clone, Default)]
pub struct TrainSpots {
    /// The viewport the points are for; `None` when there are none yet.
    pub viewport: Option<Viewport>,
    /// Each placed train's centre in map pixels.
    pub points: Vec<ScreenPx>,
    /// For each point, the index of its train in the train list it was computed from.
    pub trains: Vec<usize>,
}

impl TrainSpots {
    /// Works out where every train in `trains` is at `now` through `viewport`. Trains without
    /// a motion, or whose stretch can't be drawn, are left out.
    #[must_use]
    pub fn compute(
        geometry: &Geometry,
        trains: &[MovingTrain],
        viewport: Viewport,
        now: Timestamp,
    ) -> Self {
        let mut spots = Self {
            viewport: Some(viewport),
            points: Vec::with_capacity(trains.len()),
            trains: Vec::with_capacity(trains.len()),
        };
        for (i, moving) in trains.iter().enumerate() {
            let Some(motion) = &moving.motion else {
                continue;
            };
            if let Some(point) = geometry.position(&motion.position_at(now), &viewport) {
                spots.points.push(point);
                spots.trains.push(i);
            }
        }
        spots
    }
}

/// Paints every train in `spots` (computed from `trains`), filled with its line's colour.
pub fn paint(
    trains: &[MovingTrain],
    spots: &TrainSpots,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let diameter = px(TRAIN_DIAMETER);
    for (&point, &i) in spots.points.iter().zip(&spots.trains) {
        let Some(moving) = trains.get(i) else {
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
