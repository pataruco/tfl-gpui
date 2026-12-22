//! Hover details (M9): what the pointer is over, and what its tooltip says.
//!
//! The hit is checked again whenever something under a still pointer may have changed: on mouse
//! moves, on every frame `MapView` renders (trains moved, or the view panned or zoomed), and on
//! idle animation ticks (so a countdown still ticks over when no train moves). Each check is a
//! pass over the train points the frame already has and the station capsules, which are cached
//! until the viewport changes. The caller redraws only when [`Hover::refresh`] reports a change.

use gpui::{Pixels, Point};
use jiff::Timestamp;
use tube_core::{
    Countdown, Geometry, Hit, Line, ScreenPx, Viewport, display_destination, display_name, nearest,
};

use crate::map_view::MovingTrain;
use crate::overlay::STATUS_BAR_HEIGHT;
use crate::trains_layer::TrainSpots;

/// What a tooltip shows. Compared between checks, so the view redraws only when it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tooltip {
    /// A train.
    Train {
        /// Its line.
        line: Line,
        /// Where it terminates, as drawn on the map, if TfL says.
        destination: Option<String>,
        /// Its next stop and when it gets there: "Oxford Circus · 2 min".
        next: Option<String>,
    },
    /// A station.
    Station {
        /// Its name as drawn on the map.
        name: String,
        /// The visible lines that stop anywhere in its interchange complex (M12a), in [`Line`]
        /// order: the Tube's Paddington lists the Elizabeth line too.
        lines: Vec<Line>,
    },
}

/// Station capsules on screen for one viewport, as [`nearest`] takes them.
#[derive(Debug, Clone)]
struct StationSpots {
    viewport: Viewport,
    /// Each capsule's two ends, in map pixels.
    ends: Vec<(ScreenPx, ScreenPx)>,
    /// For each capsule, the index of its station in the network's station list.
    stations: Vec<usize>,
}

impl StationSpots {
    fn compute(geometry: &Geometry, viewport: Viewport) -> Self {
        let stations = geometry.network().stations();
        let mut spots = Self {
            viewport,
            ends: Vec::with_capacity(stations.len()),
            stations: Vec::with_capacity(stations.len()),
        };
        for (i, station) in stations.iter().enumerate() {
            if let Some(ends) = geometry.capsule(&station.id, &viewport) {
                spots.ends.push(ends);
                spots.stations.push(i);
            }
        }
        spots
    }
}

/// The pointer and the tooltip it currently shows.
#[derive(Debug, Clone, Default)]
pub struct Hover {
    /// Where the pointer was last seen, in window coordinates; `None` once it left the window.
    /// A drag can report a position outside the window, so this may lie outside the map.
    cursor: Option<Point<Pixels>>,
    /// Whether the left button is down on the map; no tooltip shows until it's up.
    pressed: bool,
    tooltip: Option<Tooltip>,
    /// Cached station capsules; recomputed when the viewport changes.
    stations: Option<StationSpots>,
}

impl Hover {
    /// Returns where the pointer was last seen, unless it left the window.
    #[must_use]
    pub fn cursor(&self) -> Option<Point<Pixels>> {
        self.cursor
    }

    /// Returns the tooltip to show, if any.
    #[must_use]
    pub fn tooltip(&self) -> Option<&Tooltip> {
        self.tooltip.as_ref()
    }

    /// Records where the pointer is (`None`: outside the window). Call [`Hover::refresh`] after.
    pub fn set_cursor(&mut self, cursor: Option<Point<Pixels>>) {
        self.cursor = cursor;
    }

    /// Records whether the left button is down on the map, which hides the tooltip wherever the
    /// pointer is and whatever moves it. Call [`Hover::refresh`] after.
    pub fn set_pressed(&mut self, pressed: bool) {
        self.pressed = pressed;
    }

    /// Forgets the cached station capsules. Whatever changes the visible lines (M10) must call
    /// this, since capsules depend on them as well as on the viewport.
    pub fn invalidate(&mut self) {
        self.stations = None;
    }

    /// Checks again what the pointer is over, with trains at `spots` (computed from `trains`)
    /// and the map's top-left corner at `origin` in the window. Returns `true` if the tooltip
    /// changed, so the view needs to redraw.
    pub fn refresh(
        &mut self,
        geometry: &Geometry,
        trains: &[MovingTrain],
        spots: &TrainSpots,
        origin: Point<Pixels>,
        now: Timestamp,
    ) -> bool {
        let tooltip = self.compute(geometry, trains, spots, origin, now);
        if tooltip == self.tooltip {
            return false;
        }
        self.tooltip = tooltip;
        true
    }

    fn compute(
        &mut self,
        geometry: &Geometry,
        trains: &[MovingTrain],
        spots: &TrainSpots,
        origin: Point<Pixels>,
        now: Timestamp,
    ) -> Option<Tooltip> {
        if self.pressed {
            return None;
        }
        let cursor = self.cursor?;
        let viewport = spots.viewport?;
        let local = cursor - origin;
        let cursor = ScreenPx {
            x: f64::from(local.x),
            y: f64::from(local.y),
        };
        if !on_visible_map(cursor, &viewport) {
            return None;
        }
        if self
            .stations
            .as_ref()
            .is_none_or(|s| s.viewport != viewport)
        {
            self.stations = Some(StationSpots::compute(geometry, viewport));
        }
        let stations = self.stations.as_ref()?;
        match nearest(&spots.points, &stations.ends, cursor)? {
            Hit::Train(i) => {
                let moving = trains.get(*spots.trains.get(i)?)?;
                Some(train_tooltip(geometry, moving, now))
            }
            Hit::Station(i) => {
                let station = geometry
                    .network()
                    .stations()
                    .get(*stations.stations.get(i)?)?;
                let lines: Vec<Line> = geometry
                    .network()
                    .hub_lines(&station.id)
                    .into_iter()
                    .filter(|line| geometry.visible().contains(line))
                    .collect();
                Some(Tooltip::Station {
                    name: display_name(&station.name),
                    lines,
                })
            }
        }
    }
}

/// Whether `cursor` (map pixels) is on the part of the map the user can see: inside the map
/// (not off the window or over the line panel) and not over the status bar, which covers the
/// bottom of the map.
fn on_visible_map(cursor: ScreenPx, viewport: &Viewport) -> bool {
    let bottom = viewport.height - f64::from(STATUS_BAR_HEIGHT);
    (0.0..viewport.width).contains(&cursor.x) && (0.0..bottom).contains(&cursor.y)
}

/// Describes a train at `now`: its line, destination, and next stop with a countdown.
fn train_tooltip(geometry: &Geometry, moving: &MovingTrain, now: Timestamp) -> Tooltip {
    let train = &moving.train;
    let next = train.next_stop(now).map(|stop| {
        let name = geometry.network().station(&stop.station).map_or_else(
            || stop.station.as_str().to_owned(),
            |s| display_name(&s.name),
        );
        format!(
            "{name} · {}",
            Countdown::until(stop.eta.duration_since(now))
        )
    });
    Tooltip::Train {
        line: train.line,
        destination: train.destination.as_deref().and_then(display_destination),
        next,
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};
    use jiff::SignedDuration;
    use tube_core::{LatLon, Location, Network, StationId, Stop, Train};

    use super::*;
    use crate::NETWORK_JSON;

    const OXFORD_CIRCUS: &str = "940GZZLUOXC";
    const WARREN_STREET: &str = "940GZZLUWRR";
    const PADDINGTON_HC: &str = "940GZZLUPAH";
    const LIVERPOOL_STREET: &str = "940GZZLULVT";
    const LIVERPOOL_STREET_MAIN_LINE: &str = "910GLIVST";

    /// A point with no station near it in [`viewport`]: see `empty_spot_is_empty`.
    const EMPTY: ScreenPx = ScreenPx { x: 20.0, y: 20.0 };

    fn now() -> Timestamp {
        "2026-12-01T12:00:00Z".parse().expect("valid timestamp")
    }

    fn at(seconds: i64) -> Timestamp {
        now() + SignedDuration::from_secs(seconds)
    }

    fn geometry() -> Geometry {
        Geometry::new(Network::parse(NETWORK_JSON).expect("embedded network parses"))
    }

    /// Street-level view of 800 by 600 px with `station` in the middle.
    fn viewport(geometry: &Geometry, station: &str) -> Viewport {
        let at = geometry
            .network()
            .station(&StationId::new(station))
            .expect("a known station")
            .pos;
        let corner = |d: f64| LatLon {
            lat: at.lat + d,
            lon: at.lon + d,
        };
        Viewport::fit(corner(-0.005), corner(0.005), 800.0, 600.0)
    }

    /// No trains, seen through `viewport`.
    fn no_trains(viewport: Viewport) -> TrainSpots {
        TrainSpots {
            viewport: Some(viewport),
            ..TrainSpots::default()
        }
    }

    fn window_point(p: ScreenPx) -> Point<Pixels> {
        #[expect(clippy::cast_possible_truncation, reason = "screen-sized numbers")]
        let (x, y) = (p.x as f32, p.y as f32);
        point(px(x), px(y))
    }

    /// The middle of `station`'s capsule.
    fn centre(geometry: &Geometry, station: &str, viewport: &Viewport) -> ScreenPx {
        let (a, b) = geometry
            .capsule(&StationId::new(station), viewport)
            .expect("a capsule");
        ScreenPx {
            x: f64::midpoint(a.x, b.x),
            y: f64::midpoint(a.y, b.y),
        }
    }

    fn train(line: Line, destination: Option<&str>, stops: &[(&str, i64)]) -> MovingTrain {
        MovingTrain {
            train: Train {
                line,
                vehicle_id: "1".to_owned(),
                destination: destination.map(str::to_owned),
                location: Location::Unknown,
                prediction_ids: Vec::new(),
                timeline: stops
                    .iter()
                    .map(|&(id, eta)| Stop {
                        station: StationId::new(id),
                        eta: at(eta),
                    })
                    .collect(),
            },
            motion: None,
        }
    }

    /// Hovers `cursor` with no trains and returns the tooltip.
    fn station_tooltip(
        geometry: &Geometry,
        viewport: Viewport,
        cursor: ScreenPx,
    ) -> Option<Tooltip> {
        let mut hover = Hover::default();
        hover.set_cursor(Some(window_point(cursor)));
        hover.refresh(geometry, &[], &no_trains(viewport), Point::default(), now());
        hover.tooltip().cloned()
    }

    fn oxford_circus() -> Tooltip {
        Tooltip::Station {
            name: "Oxford Circus".to_owned(),
            lines: vec![Line::Bakerloo, Line::Central, Line::Victoria],
        }
    }

    #[test]
    fn empty_spot_is_empty() {
        let geometry = geometry();
        let viewport = viewport(&geometry, OXFORD_CIRCUS);
        assert_eq!(station_tooltip(&geometry, viewport, EMPTY), None);
    }

    #[test]
    fn train_hit_maps_back_to_its_train() {
        let geometry = geometry();
        // The first train couldn't be placed, so point 0 is train 1.
        let trains = [
            train(Line::Central, Some("Epping"), &[(WARREN_STREET, 400)]),
            train(
                Line::Victoria,
                Some("Brixton"),
                &[(OXFORD_CIRCUS, 120), (WARREN_STREET, 240)],
            ),
        ];
        let spots = TrainSpots {
            points: vec![EMPTY],
            trains: vec![1],
            ..no_trains(viewport(&geometry, OXFORD_CIRCUS))
        };
        let mut hover = Hover::default();
        hover.set_cursor(Some(window_point(EMPTY)));
        let shown = |next: &str| Tooltip::Train {
            line: Line::Victoria,
            destination: Some("Brixton".to_owned()),
            next: Some(next.to_owned()),
        };
        let mut refresh = |t| {
            let changed = hover.refresh(&geometry, &trains, &spots, Point::default(), t);
            (changed, hover.tooltip().cloned())
        };

        assert_eq!(refresh(now()), (true, Some(shown("Oxford Circus · 2 min"))));
        // Same text a little later: nothing to redraw.
        assert_eq!(
            refresh(at(5)),
            (false, Some(shown("Oxford Circus · 2 min")))
        );
        // Only the clock moves on.
        assert_eq!(refresh(at(100)), (true, Some(shown("Oxford Circus · due"))));
        assert_eq!(
            refresh(at(121)),
            (true, Some(shown("Warren Street · 2 min")))
        );
    }

    #[test]
    fn placeholder_destination_is_left_out() {
        let moving = train(
            Line::District,
            Some("Check Front of Train"),
            &[(OXFORD_CIRCUS, 60)],
        );
        assert_eq!(
            train_tooltip(&geometry(), &moving, now()),
            Tooltip::Train {
                line: Line::District,
                destination: None,
                next: Some("Oxford Circus · 1 min".to_owned()),
            }
        );
    }

    #[test]
    fn dlr_train_reads_as_dlr() {
        // A DLR prediction as TfL sends it: no train number, no location, a station-wide id.
        let prediction = |naptan: &str, eta: i64| tube_core::Prediction {
            id: "-1339701865".to_owned(),
            vehicle_id: String::new(),
            naptan_id: naptan.to_owned(),
            station_name: "Somewhere DLR Station".to_owned(),
            line_id: "dlr".to_owned(),
            platform_name: None,
            destination_naptan_id: Some("940GZZDLBEC".to_owned()),
            destination_name: Some("Beckton DLR Station".to_owned()),
            towards: None,
            current_location: String::new(),
            time_to_station: Some(eta),
            expected_arrival: at(eta),
        };
        let geometry = geometry();
        let trains = tube_core::group_trains(
            &[
                prediction("940GZZDLCUS", 60),
                prediction("940GZZDLPRE", 180),
            ],
            geometry.network(),
        );
        assert_eq!(trains.len(), 1);
        let moving = MovingTrain {
            train: trains[0].clone(),
            motion: None,
        };
        assert_eq!(
            train_tooltip(&geometry, &moving, now()),
            Tooltip::Train {
                line: Line::Dlr,
                destination: Some("Beckton".to_owned()),
                next: Some("Custom House (for ExCel) · 1 min".to_owned()),
            }
        );
        assert_eq!(Line::Dlr.full_name(), "DLR");
    }

    #[test]
    fn station_shows_display_name_and_lines_in_order() {
        let geometry = geometry();
        let view = viewport(&geometry, OXFORD_CIRCUS);
        let cursor = centre(&geometry, OXFORD_CIRCUS, &view);
        assert_eq!(
            station_tooltip(&geometry, view, cursor),
            Some(oxford_circus())
        );

        let view = viewport(&geometry, PADDINGTON_HC);
        let cursor = centre(&geometry, PADDINGTON_HC, &view);
        assert_eq!(
            station_tooltip(&geometry, view, cursor),
            Some(Tooltip::Station {
                name: "Paddington".to_owned(),
                // The whole complex: the other Tube station's and the Elizabeth line's too.
                lines: vec![
                    Line::Bakerloo,
                    Line::Circle,
                    Line::District,
                    Line::HammersmithCity,
                    Line::Elizabeth
                ],
            })
        );
    }

    #[test]
    fn station_lists_its_complex_lines_that_are_shown() {
        let mut geometry = geometry();
        let liverpool_street = |geometry: &Geometry, id: &str| {
            let view = viewport(geometry, id);
            let cursor = centre(geometry, id, &view);
            station_tooltip(geometry, view, cursor)
        };
        let all = vec![
            Line::Central,
            Line::Circle,
            Line::HammersmithCity,
            Line::Metropolitan,
            Line::Elizabeth,
            Line::Weaver,
        ];
        // The Tube's and the Weaver's stations both list the whole complex.
        for id in [LIVERPOOL_STREET, LIVERPOOL_STREET_MAIN_LINE] {
            assert_eq!(
                liverpool_street(&geometry, id),
                Some(Tooltip::Station {
                    name: "Liverpool Street".to_owned(),
                    lines: all.clone(),
                }),
                "{id}"
            );
        }
        // A hidden line is left out, even one at another station of the complex.
        let no_elizabeth = Line::ALL
            .into_iter()
            .filter(|&l| l != Line::Elizabeth)
            .collect();
        geometry.set_visible(&no_elizabeth);
        assert_eq!(
            liverpool_street(&geometry, LIVERPOOL_STREET),
            Some(Tooltip::Station {
                name: "Liverpool Street".to_owned(),
                lines: all.into_iter().filter(|&l| l != Line::Elizabeth).collect(),
            })
        );
    }

    #[test]
    fn station_leaves_out_hidden_lines() {
        let mut geometry = geometry();
        geometry.set_visible(&[Line::Victoria].into());
        let view = viewport(&geometry, OXFORD_CIRCUS);
        let cursor = centre(&geometry, OXFORD_CIRCUS, &view);
        assert_eq!(
            station_tooltip(&geometry, view, cursor),
            Some(Tooltip::Station {
                name: "Oxford Circus".to_owned(),
                lines: vec![Line::Victoria],
            })
        );
    }

    #[test]
    fn leaving_and_pressing_hide_the_tooltip() {
        let geometry = geometry();
        let view = viewport(&geometry, OXFORD_CIRCUS);
        let cursor = window_point(centre(&geometry, OXFORD_CIRCUS, &view));
        let spots = no_trains(view);
        let mut hover = Hover::default();
        let refresh =
            |hover: &mut Hover| hover.refresh(&geometry, &[], &spots, Point::default(), now());

        hover.set_cursor(Some(cursor));
        assert!(refresh(&mut hover));
        hover.set_cursor(None);
        assert!(refresh(&mut hover));
        assert_eq!(hover.tooltip(), None);

        hover.set_cursor(Some(cursor));
        assert!(refresh(&mut hover));
        hover.set_pressed(true);
        assert!(refresh(&mut hover));
        assert_eq!(hover.tooltip(), None);
        // A scroll or pinch with the button held reports the pointer again: still hidden.
        hover.set_cursor(Some(cursor));
        assert!(!refresh(&mut hover));
        assert_eq!(hover.tooltip(), None);
        hover.set_pressed(false);
        assert!(refresh(&mut hover));
        assert_eq!(hover.tooltip(), Some(&oxford_circus()));
    }

    #[test]
    fn origin_is_subtracted_from_the_cursor() {
        let geometry = geometry();
        let view = viewport(&geometry, OXFORD_CIRCUS);
        let origin = point(px(40.0), px(70.0));
        let cursor = window_point(centre(&geometry, OXFORD_CIRCUS, &view)) + origin;
        let mut hover = Hover::default();
        hover.set_cursor(Some(cursor));
        hover.refresh(&geometry, &[], &no_trains(view), origin, now());
        assert_eq!(hover.tooltip(), Some(&oxford_circus()));
    }

    #[test]
    fn changed_viewport_moves_the_capsules() {
        let geometry = geometry();
        let mut view = viewport(&geometry, OXFORD_CIRCUS);
        let cursor = window_point(centre(&geometry, OXFORD_CIRCUS, &view));
        let mut hover = Hover::default();
        hover.set_cursor(Some(cursor));
        hover.refresh(&geometry, &[], &no_trains(view), Point::default(), now());
        assert_eq!(hover.tooltip(), Some(&oxford_circus()));
        view.pan_by(50.0, 30.0);
        hover.refresh(&geometry, &[], &no_trains(view), Point::default(), now());
        assert_eq!(hover.tooltip(), None);
        hover.set_cursor(Some(cursor + point(px(50.0), px(30.0))));
        hover.refresh(&geometry, &[], &no_trains(view), Point::default(), now());
        assert_eq!(hover.tooltip(), Some(&oxford_circus()));
    }

    #[test]
    fn nothing_off_screen_or_under_the_status_bar() {
        let geometry = geometry();
        let base = viewport(&geometry, OXFORD_CIRCUS);
        let start = centre(&geometry, OXFORD_CIRCUS, &base);
        // Pans the station to `to`, then points straight at it.
        let tooltip_at = |x: f64, y: f64| {
            let mut view = base;
            view.pan_by(x - start.x, y - start.y);
            let cursor = centre(&geometry, OXFORD_CIRCUS, &view);
            station_tooltip(&geometry, view, cursor)
        };
        let bar_top = 600.0 - f64::from(STATUS_BAR_HEIGHT);

        assert_eq!(tooltip_at(400.0, bar_top - 2.0), Some(oxford_circus()));
        assert_eq!(tooltip_at(400.0, bar_top + 2.0), None, "under the bar");
        assert_eq!(tooltip_at(-20.0, 300.0), None, "left");
        assert_eq!(tooltip_at(820.0, 300.0), None, "right");
        assert_eq!(tooltip_at(400.0, -20.0), None, "above");
        assert_eq!(tooltip_at(400.0, 620.0), None, "below");
    }
}
