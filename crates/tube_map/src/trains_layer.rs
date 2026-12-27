//! Paints a dot for every train at where its motion puts it right now.

use gpui::{BorderStyle, Bounds, Hsla, Pixels, Point, Window, fill, outline, px, rgb, size};
use jiff::Timestamp;
use tube_core::{Geometry, ScreenPx, Viewport};

use crate::map_view::MovingTrain;
use crate::network_layer::{Theme, to_point};

/// Diameter of a train dot: clearly bigger than a station capsule's width (6.5 px) and the line
/// width (3 px), so trains stand out on top of both.
const TRAIN_DIAMETER: f32 = 10.0;

/// Outline width of a train dot.
const TRAIN_BORDER: f32 = 1.5;

/// Diameter of the ring around the followed train (M13): leaves a gap around the dot, so the
/// ring reads as a marker and not as a bigger train.
const RING_DIAMETER: f32 = 22.0;

/// Width of that ring.
const RING_WIDTH: f32 = 2.5;

/// Width of the contrasting edge on each side of the ring.
const RING_HALO: f32 = 1.5;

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
    /// Works out where every train in `trains` is at `now` through `viewport`. Trains of hidden
    /// lines, trains without a motion, and trains whose stretch can't be drawn are left out.
    ///
    /// A train is hidden by its own line, not by the track it's on: a District train on a
    /// Circle fallback edge hides with the District.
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
            if !geometry.visible().contains(&moving.train.line) {
                continue;
            }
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

/// Paints every train in `spots` (computed from `trains`), filled with its line's colour. The
/// train at index `followed` goes last, above the others, with a ring around it (M13).
pub fn paint(
    trains: &[MovingTrain],
    spots: &TrainSpots,
    followed: Option<usize>,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
) {
    let diameter = px(TRAIN_DIAMETER);
    for (at, i) in paint_order(spots, followed) {
        let Some(moving) = trains.get(i) else {
            continue;
        };
        let centre = to_point(bounds.origin, at);
        if followed == Some(i) {
            let halo = RING_WIDTH + 2.0 * RING_HALO;
            paint_ring(
                centre,
                RING_DIAMETER + 2.0 * RING_HALO,
                halo,
                theme.follow_halo,
                window,
            );
            paint_ring(centre, RING_DIAMETER, RING_WIDTH, theme.follow_ring, window);
        }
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

/// The trains in `spots`, each with its index in the train list, in the order they're painted:
/// as listed, but the one at index `followed` last.
fn paint_order(
    spots: &TrainSpots,
    followed: Option<usize>,
) -> impl Iterator<Item = (ScreenPx, usize)> + '_ {
    let all = || {
        spots
            .points
            .iter()
            .copied()
            .zip(spots.trains.iter().copied())
    };
    all()
        .filter(move |&(_, i)| followed != Some(i))
        .chain(all().filter(move |&(_, i)| followed == Some(i)))
}

/// Paints a see-through ring of outer diameter `diameter` around `centre`.
fn paint_ring(centre: Point<Pixels>, diameter: f32, width: f32, colour: Hsla, window: &mut Window) {
    let side = px(diameter);
    let bounds = Bounds::centered_at(centre, size(side, side));
    window.paint_quad(
        outline(bounds, colour, BorderStyle::Solid)
            .corner_radii(side / 2.0)
            .border_widths(px(width)),
    );
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use tube_core::{LatLon, Line, Location, Motion, Network, StationId, TrackPos, Train};

    use super::*;
    use crate::NETWORK_JSON;

    const GLOUCESTER_ROAD: &str = "940GZZLUGTR";
    const SOUTH_KENSINGTON: &str = "940GZZLUSKS";

    fn now() -> Timestamp {
        "2026-12-01T12:00:00Z".parse().expect("valid timestamp")
    }

    /// A `line` train standing halfway along `track`'s edge from Gloucester Road to South
    /// Kensington.
    fn train(line: Line, track: Line, network: &Network) -> MovingTrain {
        let train = Train {
            line,
            vehicle_id: "1".to_owned(),
            destination: None,
            location: Location::Unknown,
            prediction_ids: Vec::new(),
            timeline: Vec::new(),
        };
        let start = TrackPos {
            line: track,
            from: StationId::new(GLOUCESTER_ROAD),
            to: StationId::new(SOUTH_KENSINGTON),
            progress: 0.5,
        };
        let motion = Motion::new(start, now(), &train, network, 20.0);
        MovingTrain {
            train,
            motion: Some(motion),
        }
    }

    fn viewport() -> Viewport {
        let corner = |d: f64| LatLon {
            lat: 51.494 + d,
            lon: -0.18 + d,
        };
        Viewport::fit(corner(-0.01), corner(0.01), 800.0, 600.0)
    }

    fn shown(geometry: &Geometry, trains: &[MovingTrain]) -> Vec<usize> {
        TrainSpots::compute(geometry, trains, viewport(), now()).trains
    }

    #[test]
    fn trains_of_hidden_lines_are_left_out() {
        let network = Network::parse(NETWORK_JSON).expect("embedded network parses");
        let mut geometry = Geometry::new(network.clone());
        // A District train on Circle track (a fallback edge), and a Circle train.
        let trains = [
            train(Line::District, Line::Circle, &network),
            train(Line::Circle, Line::Circle, &network),
        ];
        assert_eq!(shown(&geometry, &trains), vec![0, 1]);
        let all_but = |hidden: Line| -> BTreeSet<Line> {
            Line::ALL.into_iter().filter(|&l| l != hidden).collect()
        };
        geometry.set_visible(&all_but(Line::District));
        assert_eq!(shown(&geometry, &trains), vec![1]);
        geometry.set_visible(&BTreeSet::new());
        assert_eq!(shown(&geometry, &trains), Vec::<usize>::new());
    }

    #[test]
    fn followed_train_is_painted_last() {
        let at = |x: f64| ScreenPx { x, y: 0.0 };
        // Train 1 isn't drawn, so points and train indices differ.
        let spots = TrainSpots {
            viewport: Some(viewport()),
            points: vec![at(0.0), at(2.0), at(3.0)],
            trains: vec![0, 2, 3],
        };
        let order =
            |followed| -> Vec<(ScreenPx, usize)> { paint_order(&spots, followed).collect() };
        assert_eq!(order(None), [(at(0.0), 0), (at(2.0), 2), (at(3.0), 3)]);
        assert_eq!(order(Some(2)), [(at(0.0), 0), (at(3.0), 3), (at(2.0), 2)]);
        assert_eq!(order(Some(1)), order(None), "not on screen");
    }

    #[test]
    fn visible_train_on_hidden_track_is_still_drawn() {
        let network = Network::parse(NETWORK_JSON).expect("embedded network parses");
        let mut geometry = Geometry::new(network.clone());
        // A Circle train placed on District track while District is hidden rides the Circle.
        let trains = [train(Line::Circle, Line::District, &network)];
        geometry.set_visible(&[Line::Circle].into());
        let spots = TrainSpots::compute(&geometry, &trains, viewport(), now());
        assert_eq!(spots.trains, vec![0]);
        let circle = train(Line::Circle, Line::Circle, &network);
        let own = TrainSpots::compute(&geometry, &[circle], viewport(), now());
        assert_eq!(spots.points, own.points);
    }
}
