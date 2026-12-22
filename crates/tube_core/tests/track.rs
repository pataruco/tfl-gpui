//! Tests for real track curves (milestone M6): chaining OSM ways, snapping stations, cutting
//! curves, the matching rules, and per-zoom simplification.

use std::collections::HashMap;

use tube_core::{
    Edge, Fallback, Geometry, LatLon, Line, Network, OsmRoute, OsmSnapshot, OsmStop, OsmWay,
    Outcome, Station, StationId, Track, Viewport, chain_ways, curve_network, distance_m,
    line_from_tags, parse_full_relation, parse_route_ids, routes_query, warp_join,
};

// --- Helpers: build small worlds in metres east/north of a point in London ---

const ORIGIN: LatLon = LatLon {
    lat: 51.5,
    lon: -0.1,
};

/// The point `east` metres east and `north` metres north of [`ORIGIN`].
fn at(east: f64, north: f64) -> LatLon {
    let cos = 51.5_f64.to_radians().cos();
    LatLon {
        lat: ORIGIN.lat + north / 111_320.0,
        lon: ORIGIN.lon + east / (111_320.0 * cos),
    }
}

fn station(id: &str, pos: LatLon) -> Station {
    Station {
        id: StationId::new(id),
        name: id.to_owned(),
        pos,
        lines: vec![Line::Victoria],
        hub: None,
    }
}

fn edge(a: &str, b: &str, stations: &[Station]) -> Edge {
    let pos = |id: &str| {
        stations
            .iter()
            .find(|s| s.id.as_str() == id)
            .expect("edge station exists")
            .pos
    };
    Edge {
        line: Line::Victoria,
        a: StationId::new(a),
        b: StationId::new(b),
        path: vec![pos(a), pos(b)],
    }
}

fn stop(pos: LatLon) -> OsmStop {
    OsmStop {
        name: String::new(),
        pos,
    }
}

/// Adds a Victoria route made of one way through `track`, stopping at `stops`.
fn add_route(osm: &mut OsmSnapshot, id: u64, name: &str, track: Vec<LatLon>, stops: Vec<LatLon>) {
    add_line_route(osm, Line::Victoria, id, name, track, stops);
}

/// Adds a route of `line` made of one way through `track`, stopping at `stops`.
fn add_line_route(
    osm: &mut OsmSnapshot,
    line: Line,
    id: u64,
    name: &str,
    track: Vec<LatLon>,
    stops: Vec<LatLon>,
) {
    let route = OsmRoute {
        id,
        version: 1,
        line,
        name: name.to_owned(),
        ways: vec![id * 10],
        stops: stops.into_iter().map(stop).collect(),
    };
    let way = OsmWay {
        id: id * 10,
        points: track,
    };
    osm.insert(route, [way]);
}

fn only_outcome(network: &Network, osm: &OsmSnapshot) -> (Network, Outcome) {
    let (curved, reports) = curve_network(network, osm);
    assert_eq!(reports.len(), 1);
    (curved, reports[0].outcome.clone())
}

// --- Chaining ---

#[test]
fn chains_ways_reversing_the_middle_one() {
    let (a, b, c, d) = (at(0.0, 0.0), at(100.0, 0.0), at(200.0, 0.0), at(300.0, 0.0));
    let ways: [&[LatLon]; 3] = [&[a, b], &[c, b], &[c, d]];
    assert_eq!(chain_ways(&ways), vec![vec![a, b, c, d]]);
}

#[test]
fn chains_ways_turning_the_first_one_round() {
    let (a, b, c) = (at(0.0, 0.0), at(100.0, 0.0), at(200.0, 0.0));
    let ways: [&[LatLon]; 2] = [&[b, a], &[b, c]];
    assert_eq!(chain_ways(&ways), vec![vec![a, b, c]]);
}

#[test]
fn a_gap_starts_a_new_chain() {
    let (a, b, c, d) = (at(0.0, 0.0), at(100.0, 0.0), at(200.0, 0.0), at(300.0, 0.0));
    let ways: [&[LatLon]; 2] = [&[a, b], &[c, d]];
    assert_eq!(chain_ways(&ways), vec![vec![a, b], vec![c, d]]);
}

// --- Snapping and cutting ---

#[test]
fn a_point_10_m_off_the_track_snaps_onto_it() {
    let track = Track::new(vec![at(0.0, 0.0), at(1000.0, 0.0)]);
    let passes = track.passes(at(400.0, 10.0), 300.0);
    assert_eq!(passes.len(), 1);
    assert!(
        (passes[0].distance_m - 10.0).abs() < 0.01,
        "{:?}",
        passes[0]
    );
    assert!((passes[0].along_m - 400.0).abs() < 0.01);
    assert!(distance_m(passes[0].point, at(400.0, 0.0)) < 0.01);
}

#[test]
fn a_point_500_m_away_does_not_snap() {
    let track = Track::new(vec![at(0.0, 0.0), at(1000.0, 0.0)]);
    assert_eq!(track.passes(at(400.0, 500.0), 300.0), Vec::new());
}

#[test]
fn a_loop_passing_a_point_twice_gives_two_passes() {
    // Out east along y = 0, round, and back west along y = 100: both runs pass (500, 50).
    let track = Track::new(vec![
        at(0.0, 0.0),
        at(1000.0, 0.0),
        at(2000.0, 1000.0),
        at(1000.0, 100.0),
        at(0.0, 100.0),
    ]);
    assert_eq!(track.passes(at(500.0, 50.0), 300.0).len(), 2);
}

#[test]
fn cutting_starts_and_ends_at_the_snap_points() {
    let track = Track::new(vec![
        at(0.0, 0.0),
        at(100.0, 0.0),
        at(200.0, 50.0),
        at(300.0, 0.0),
    ]);
    let from = track.passes(at(50.0, 5.0), 300.0)[0];
    let to = track.passes(at(280.0, -5.0), 300.0)[0];
    let cut = track.cut(&from, &to);
    assert_eq!(cut.first(), Some(&from.point));
    assert_eq!(cut.last(), Some(&to.point));
    assert_eq!(&cut[1..3], &[at(100.0, 0.0), at(200.0, 50.0)]);

    // Cutting the other way gives the same track, reversed.
    let mut back = track.cut(&to, &from);
    back.reverse();
    assert_eq!(back, cut);
}

#[test]
fn warp_join_lands_the_ends_on_the_stations() {
    let path = vec![at(0.0, 0.0), at(500.0, 0.0), at(1000.0, 0.0)];
    let (a, b) = (at(0.0, 40.0), at(1000.0, -40.0));
    let warped = warp_join(&path, a, b);
    assert_eq!(warped.len(), 3);
    assert!(distance_m(warped[0], a) < 0.01);
    assert!(distance_m(warped[2], b) < 0.01);
    // Halfway along, the two shifts cancel out.
    assert!(distance_m(warped[1], at(500.0, 0.0)) < 0.01);
}

// --- Matching rules ---

/// Two stations 1 km apart; the track bows 100 m north between them.
fn two_stations() -> (Network, Vec<LatLon>) {
    let stations = vec![station("A", at(0.0, 0.0)), station("B", at(1000.0, 0.0))];
    let edges = vec![edge("A", "B", &stations)];
    let bow = vec![
        at(-200.0, 0.0),
        at(0.0, 0.0),
        at(500.0, 100.0),
        at(1000.0, 0.0),
        at(1200.0, 0.0),
    ];
    (Network::new(stations, edges), bow)
}

#[test]
fn an_edge_follows_the_track_of_a_route_serving_it() {
    let (network, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "Victoria: A → B",
        bow,
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
    );
    let (curved, outcome) = only_outcome(&network, &osm);
    let Outcome::Curved(curve) = outcome else {
        panic!("expected a curve, got {outcome:?}");
    };
    assert!(curve.served);
    assert_eq!(curve.relation, 1);
    let path = &curved.edges()[0].path;
    assert_eq!(path.len(), 3);
    assert!(distance_m(path[1], at(500.0, 100.0)) < 0.01);
}

#[test]
fn a_route_serving_the_edge_beats_one_that_snaps_closer() {
    // Route 2's track is straight through both stations (snaps at 0 m) but its stops say it
    // runs elsewhere; route 1 stops at A then B, so its bowed track wins.
    let (network, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    let bow_shifted: Vec<LatLon> = bow
        .iter()
        .map(|p| LatLon {
            lat: p.lat + 20.0 / 111_320.0,
            lon: p.lon,
        })
        .collect();
    add_route(
        &mut osm,
        1,
        "serving",
        bow_shifted,
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
    );
    add_route(
        &mut osm,
        2,
        "elsewhere",
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
        vec![at(5000.0, 5000.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(&outcome, Outcome::Curved(c) if c.relation == 1 && c.served),
        "{outcome:?}"
    );
}

#[test]
fn a_partial_track_snapped_far_does_not_crowd_out_a_real_curve() {
    // Route 1 is a real curve through both stations (×1.35, 0 m snaps). Route 2 holds only a
    // 600 m piece of track 100 m to the side: shorter than the straight line, snapped 224 m.
    // Its ratio under 1 mustn't narrow the window and push route 1 out.
    let (network, _) = two_stations();
    let stops = || vec![at(0.0, 0.0), at(1000.0, 0.0)];
    let curve = vec![
        at(-200.0, 0.0),
        at(0.0, 0.0),
        at(500.0, 450.0),
        at(1000.0, 0.0),
        at(1200.0, 0.0),
    ];
    let partial = vec![at(200.0, -100.0), at(800.0, -100.0)];
    let mut osm = OsmSnapshot::default();
    add_route(&mut osm, 1, "real curve", curve, stops());
    add_route(&mut osm, 2, "partial", partial, stops());
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(&outcome, Outcome::Curved(c) if c.relation == 1),
        "{outcome:?}"
    );
}

#[test]
fn with_no_serving_route_any_route_of_the_line_is_used() {
    let (network, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    add_route(&mut osm, 1, "no stops", bow, Vec::new());
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(&outcome, Outcome::Curved(c) if !c.served),
        "{outcome:?}"
    );
}

#[test]
fn sidings_are_ignored() {
    let (network, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    let stops = vec![at(0.0, 0.0), at(1000.0, 0.0)];
    add_route(
        &mut osm,
        1,
        "Victoria line: Northumberland Park Depot",
        bow,
        stops,
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert_eq!(outcome, Outcome::Straight(Fallback::NoTrack));
}

#[test]
fn a_station_500_m_from_any_track_keeps_the_straight_line() {
    let (network, _) = two_stations();
    let mut osm = OsmSnapshot::default();
    let far = vec![at(0.0, 500.0), at(1000.0, 500.0)];
    add_route(&mut osm, 1, "far", far, vec![at(0.0, 0.0), at(1000.0, 0.0)]);
    let (curved, outcome) = only_outcome(&network, &osm);
    assert_eq!(outcome, Outcome::Straight(Fallback::NoTrack));
    assert_eq!(curved.edges()[0].path, vec![at(0.0, 0.0), at(1000.0, 0.0)]);
}

#[test]
fn a_loop_is_cut_between_its_closest_passes() {
    // The track passes A, runs east past B, loops round and passes A and B again: the cut must
    // be the 1 km between neighbouring passes, not a trip round the loop.
    let stations = vec![station("A", at(0.0, 0.0)), station("B", at(1000.0, 0.0))];
    let edges = vec![edge("A", "B", &stations)];
    let network = Network::new(stations, edges);
    let track = vec![
        at(0.0, -20.0),
        at(1000.0, -20.0),
        at(3000.0, 2000.0),
        at(-2000.0, 2000.0),
        at(0.0, 20.0),
        at(1000.0, 20.0),
    ];
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "loop",
        track,
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    let Outcome::Curved(curve) = outcome else {
        panic!("expected a curve, got {outcome:?}");
    };
    assert!((curve.ratio - 1.0).abs() < 0.01, "ratio {}", curve.ratio);
}

#[test]
fn a_terminus_beyond_reach_snaps_to_the_end_of_its_routes_track() {
    // B is 330 m past the end of the track, but the route's own stop for B is at the end.
    let stations = vec![station("A", at(0.0, 0.0)), station("B", at(1330.0, 0.0))];
    let edges = vec![edge("A", "B", &stations)];
    let network = Network::new(stations, edges);
    let track = vec![at(-100.0, 0.0), at(1000.0, 0.0)];

    let mut with_stop = OsmSnapshot::default();
    let stops = vec![at(0.0, 0.0), at(1010.0, 0.0)];
    add_route(&mut with_stop, 1, "to B", track.clone(), stops);
    let (_, outcome) = only_outcome(&network, &with_stop);
    assert!(
        matches!(&outcome, Outcome::Curved(c) if c.terminus),
        "{outcome:?}"
    );

    let mut without_stop = OsmSnapshot::default();
    add_route(&mut without_stop, 1, "to B", track, vec![at(0.0, 0.0)]);
    let (_, outcome) = only_outcome(&network, &without_stop);
    assert_eq!(outcome, Outcome::Straight(Fallback::NoTrack));
}

#[test]
fn a_long_detour_past_another_station_is_rejected() {
    // From A to B the only track swings 1.5 km north through C: wrong way, keep it straight.
    let stations = vec![
        station("A", at(0.0, 0.0)),
        station("B", at(1000.0, 0.0)),
        station("C", at(500.0, 1500.0)),
    ];
    let edges = vec![edge("A", "B", &stations)];
    let network = Network::new(stations, edges);
    let track = vec![at(0.0, 0.0), at(500.0, 1500.0), at(1000.0, 0.0)];
    let mut osm = OsmSnapshot::default();
    add_route(&mut osm, 1, "via C", track, Vec::new());
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(&outcome, Outcome::Straight(Fallback::Detour { past, .. }) if past.as_str() == "C"),
        "{outcome:?}"
    );
}

#[test]
fn a_long_curve_past_no_station_is_kept() {
    // A real loop with nothing on it (like Heathrow's T4 loop) stays curved.
    let (network, _) = two_stations();
    let track = vec![at(0.0, 0.0), at(500.0, 1500.0), at(1000.0, 0.0)];
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "loop",
        track,
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(&outcome, Outcome::Curved(c) if c.ratio > 3.0),
        "{outcome:?}"
    );
}

#[test]
fn an_edge_shorter_than_its_snapping_stays_straight() {
    // Stations 150 m apart, each snapped 120 m sideways onto a parallel track.
    let stations = vec![station("A", at(0.0, 0.0)), station("B", at(150.0, 0.0))];
    let edges = vec![edge("A", "B", &stations)];
    let network = Network::new(stations, edges);
    let track = vec![at(-500.0, 120.0), at(500.0, 120.0)];
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "beside",
        track,
        vec![at(0.0, 120.0), at(150.0, 120.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(outcome, Outcome::Straight(Fallback::ShortEdge { .. })),
        "{outcome:?}"
    );
}

#[test]
fn curving_twice_gives_the_same_network() {
    let (network, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "A → B",
        bow,
        vec![at(0.0, 0.0), at(1000.0, 0.0)],
    );
    let (once, _) = curve_network(&network, &osm);
    let (twice, _) = curve_network(&once, &osm);
    assert_eq!(once.edges(), twice.edges());
}

// --- Which routes an edge's curve comes from ---

/// Stations A at the origin and B 1 km east, on `lines`, with one edge of `line` between them.
fn east_west_on(line: Line, lines: &[Line]) -> Network {
    let station = |id: &str, pos| Station {
        id: StationId::new(id),
        name: id.to_owned(),
        pos,
        lines: lines.to_vec(),
        hub: None,
    };
    let stations = vec![station("A", at(0.0, 0.0)), station("B", at(1000.0, 0.0))];
    let edges = vec![Edge {
        line,
        a: StationId::new("A"),
        b: StationId::new("B"),
        path: vec![at(0.0, 0.0), at(1000.0, 0.0)],
    }];
    Network::new(stations, edges)
}

/// A straight track `north` metres north of A–B, running past both ends.
fn track_at(north: f64) -> Vec<LatLon> {
    vec![at(-200.0, north), at(1200.0, north)]
}

fn relation_of(outcome: &Outcome) -> Option<u64> {
    match outcome {
        Outcome::Curved(curve) => Some(curve.relation),
        Outcome::Straight(_) => None,
    }
}

#[test]
fn prefers_routes_running_from_the_lower_station_id_to_the_higher() {
    // The two directions' tracks run apart; both lines sharing them must pick the same one.
    let network = east_west_on(Line::Victoria, &[Line::Victoria]);
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "B → A",
        track_at(20.0),
        vec![at(1000.0, 20.0), at(0.0, 20.0)],
    );
    add_route(
        &mut osm,
        2,
        "A → B",
        track_at(-20.0),
        vec![at(0.0, -20.0), at(1000.0, -20.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert_eq!(relation_of(&outcome), Some(2), "{outcome:?}");
}

#[test]
fn a_route_whose_own_stop_is_off_its_track_is_not_used() {
    // Route 1 runs the preferred way, but its stop at B lies 300 m from its track: a way is
    // missing from the relation, so its track there is some other line's.
    let network = east_west_on(Line::Victoria, &[Line::Victoria]);
    let mut osm = OsmSnapshot::default();
    add_route(
        &mut osm,
        1,
        "A → B",
        track_at(20.0),
        vec![at(0.0, 20.0), at(1000.0, 300.0)],
    );
    add_route(
        &mut osm,
        2,
        "B → A",
        track_at(-20.0),
        vec![at(1000.0, -20.0), at(0.0, -20.0)],
    );
    let (_, outcome) = only_outcome(&network, &osm);
    assert_eq!(relation_of(&outcome), Some(2), "{outcome:?}");
}

#[test]
fn borrows_a_route_from_a_line_sharing_the_track() {
    let network = east_west_on(Line::Circle, &[Line::Circle, Line::District]);
    let mut osm = OsmSnapshot::default();
    let broken = vec![at(0.0, 20.0), at(1000.0, 300.0)];
    add_line_route(&mut osm, Line::Circle, 1, "A → B", track_at(20.0), broken);
    let good = vec![at(0.0, -20.0), at(1000.0, -20.0)];
    add_line_route(&mut osm, Line::District, 2, "A → B", track_at(-20.0), good);
    let (_, reports) = curve_network(&network, &osm);
    let circle = reports
        .iter()
        .find(|r| r.line == Line::Circle)
        .expect("a Circle edge");
    let Outcome::Curved(curve) = &circle.outcome else {
        panic!("{:?}", circle.outcome);
    };
    assert_eq!(
        (curve.relation, curve.borrowed_from),
        (2, Some(Line::District))
    );
}

#[test]
fn does_not_borrow_from_a_line_on_other_track() {
    let network = east_west_on(Line::Victoria, &[Line::Victoria, Line::Bakerloo]);
    let mut osm = OsmSnapshot::default();
    let stops = vec![at(0.0, -20.0), at(1000.0, -20.0)];
    add_line_route(&mut osm, Line::Bakerloo, 2, "A → B", track_at(-20.0), stops);
    let (_, outcome) = only_outcome(&network, &osm);
    assert!(
        matches!(outcome, Outcome::Straight(Fallback::NoTrack)),
        "{outcome:?}"
    );
}

// --- OSM parsing and the snapshot ---

const FULL_RELATION: &str = r#"{"elements": [
  {"type": "node", "id": 1, "lat": 51.50, "lon": -0.10, "tags": {"name": "Alpha"}},
  {"type": "node", "id": 2, "lat": 51.51, "lon": -0.10},
  {"type": "node", "id": 3, "lat": 51.52, "lon": -0.10, "tags": {"name": "Beta"}},
  {"type": "node", "id": 4, "lat": 51.53, "lon": -0.10},
  {"type": "way", "id": 10, "nodes": [1, 2, 3]},
  {"type": "way", "id": 11, "nodes": [4, 3]},
  {"type": "way", "id": 12, "nodes": [1, 4]},
  {"type": "relation", "id": 99, "version": 7, "tags": {"route": "subway", "ref": "Hammersmith & City", "name": "H&C: Alpha → Beta"},
   "members": [
     {"type": "node", "ref": 1, "role": "stop_entry_only"},
     {"type": "way", "ref": 10, "role": ""},
     {"type": "way", "ref": 11, "role": ""},
     {"type": "way", "ref": 12, "role": "platform"},
     {"type": "node", "ref": 3, "role": "stop"}
   ]}
]}"#;

#[test]
fn parses_a_route_relation_from_the_osm_api() {
    let (route, ways) = parse_full_relation(FULL_RELATION, 99)
        .expect("valid JSON parses")
        .expect("relation 99 is a Tube route");
    assert_eq!(route.line, Line::HammersmithCity);
    assert_eq!(route.version, 7);
    assert_eq!(route.ways, vec![10, 11], "platform ways aren't track");
    assert_eq!(ways.len(), 2);
    assert_eq!((ways[0].id, ways[0].points.len()), (10, 3));
    let names: Vec<&str> = route.stops.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta"]);
}

#[test]
fn a_relation_that_is_not_a_tube_route_is_skipped() {
    let other = FULL_RELATION.replace("Hammersmith & City", "Elizabeth");
    assert_eq!(parse_full_relation(&other, 99).expect("parses"), None);
    assert_eq!(
        parse_full_relation(FULL_RELATION, 42).expect("parses"),
        None
    );
}

#[test]
fn parses_route_ids_from_overpass_keeping_our_lines() {
    // The three ways our rail lines are tagged (2026-12-22): the Elizabeth line and most
    // Overground routes say `network=National Rail`, Liberty `network=London Overground` with no
    // `network:metro`. The DLR's are `route=light_rail` with a service code as `ref`, found by
    // their network.
    let answer = r#"{"elements": [
      {"type": "relation", "id": 5, "tags": {"route": "subway", "ref": "Victoria"}},
      {"type": "relation", "id": 3, "tags": {"route": "subway", "ref": "Elizabeth"}},
      {"type": "relation", "id": 4, "tags": {"route": "subway", "ref": "Waterloo & City"}},
      {"type": "relation", "id": 5, "tags": {"route": "subway", "ref": "Victoria"}},
      {"type": "relation", "id": 14773905, "tags": {"route": "train", "network": "National Rail",
        "network:metro": "Elizabeth line", "ref": "Elizabeth"}},
      {"type": "relation", "id": 9674325, "tags": {"route": "train", "network": "National Rail",
        "network:metro": "London Overground", "ref": "Mildmay"}},
      {"type": "relation", "id": 9752356, "tags": {"route": "train",
        "network": "London Overground", "ref": "Liberty"}},
      {"type": "relation", "id": 7, "tags": {"route": "train", "ref": "Elizabeth line"}},
      {"type": "relation", "id": 8, "tags": {"route": "train", "ref": "Victoria"}},
      {"type": "relation", "id": 7772554, "tags": {"route": "light_rail",
        "network": "Docklands Light Railway", "ref": "B-L"}},
      {"type": "relation", "id": 9, "tags": {"route": "light_rail", "network": "Tramlink"}},
      {"type": "relation", "id": 10, "tags": {"route": "train",
        "network": "Docklands Light Railway", "ref": "B-L"}}
    ]}"#;
    assert_eq!(
        parse_route_ids(answer).expect("parses"),
        vec![4, 5, 7_772_554, 9_674_325, 9_752_356, 14_773_905]
    );
}

/// OSM tags as key–value pairs.
type Tags<'a> = &'a [(&'a str, &'a str)];

#[test]
fn line_from_tags_needs_route_and_ref() {
    let tags = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    };
    let cases: [(Tags, Option<Line>); 12] = [
        (
            &[("route", "subway"), ("ref", "Hammersmith & City")],
            Some(Line::HammersmithCity),
        ),
        (
            &[("route", "train"), ("ref", "Elizabeth")],
            Some(Line::Elizabeth),
        ),
        (
            &[("route", "train"), ("ref", "Windrush")],
            Some(Line::Windrush),
        ),
        (&[("route", "subway"), ("ref", "Windrush")], None),
        (&[("route", "train"), ("ref", "Central")], None),
        (&[("ref", "Central")], None),
        (&[("route", "train")], None),
        // The DLR: by its network, whatever the service code.
        (
            &[
                ("route", "light_rail"),
                ("network", "Docklands Light Railway"),
                ("ref", "S-L"),
            ],
            Some(Line::Dlr),
        ),
        (
            &[
                ("route", "light_rail"),
                ("network", "Docklands Light Railway"),
            ],
            Some(Line::Dlr),
        ),
        (&[("route", "light_rail"), ("network", "Tramlink")], None),
        (&[("route", "light_rail"), ("ref", "DLR")], None),
        (
            &[("route", "subway"), ("network", "Docklands Light Railway")],
            None,
        ),
    ];
    for (pairs, want) in cases {
        assert_eq!(line_from_tags(&tags(pairs)), want, "{pairs:?}");
    }
}

#[test]
fn routes_query_asks_for_every_line() {
    let query = routes_query();
    assert!(
        query.contains(r#"relation["route"="subway"]["network"="London Underground"];"#),
        "{query}"
    );
    assert!(
        query.contains(r#"relation["route"="light_rail"]["network"="Docklands Light Railway"];"#),
        "{query}"
    );
    assert!(
        query.contains(
            r#"relation["route"="train"]["ref"~"^(Elizabeth|Liberty|Lioness|Mildmay|Suffragette|Weaver|Windrush)$"](51.2,-1.1,51.9,0.5);"#
        ),
        "{query}"
    );
    assert!(
        query.starts_with("[out:json]") && query.ends_with("out tags;"),
        "{query}"
    );
    assert!(!query.contains('\n'), "{query}");
}

#[test]
fn a_dlr_relation_from_the_osm_api_is_kept() {
    let dlr = FULL_RELATION.replace(
        r#""route": "subway", "ref": "Hammersmith & City""#,
        r#""route": "light_rail", "network": "Docklands Light Railway", "ref": "B-L""#,
    );
    let (route, _) = parse_full_relation(&dlr, 99)
        .expect("parses")
        .expect("a DLR route");
    assert_eq!(route.line, Line::Dlr);
}

#[test]
fn a_rail_relation_from_the_osm_api_is_kept() {
    let rail = FULL_RELATION.replace(
        r#""route": "subway", "ref": "Hammersmith & City""#,
        r#""route": "train", "network": "National Rail", "ref": "Suffragette""#,
    );
    let (route, _) = parse_full_relation(&rail, 99)
        .expect("parses")
        .expect("a Suffragette route");
    assert_eq!(route.line, Line::Suffragette);
}

#[test]
fn a_snapshot_round_trips_through_its_file() {
    let (_, bow) = two_stations();
    let mut osm = OsmSnapshot::default();
    add_route(&mut osm, 1, "A → B", bow, vec![at(0.0, 0.0)]);
    let path = std::env::temp_dir().join(format!("tube_core_osm_{}.json", std::process::id()));
    osm.save(&path).expect("saves");
    let loaded = OsmSnapshot::load(&path).expect("loads");
    let _ = std::fs::remove_file(&path);
    assert_eq!(loaded, osm);
}

// --- Per-zoom simplification ---

#[test]
fn zoomed_out_paths_are_simpler_but_keep_their_ends() {
    // A 2 km wiggle with a point every 10 m, wobbling 1 m either side.
    let path: Vec<LatLon> = (0..=200)
        .map(|i| at(f64::from(i) * 10.0, if i % 2 == 0 { 1.0 } else { -1.0 }))
        .collect();
    let stations = vec![station("A", path[0]), station("B", path[200])];
    let mut edge = edge("A", "B", &stations);
    edge.path.clone_from(&path);
    let geometry = Geometry::new(Network::new(stations, vec![edge]));

    // Since M7 the simplified copies are the strands, reached through `screen_path`.
    let (a, b) = (StationId::new("A"), StationId::new("B"));
    let at_zoom = |zoom: f64| {
        let viewport = Viewport {
            center: ORIGIN,
            zoom,
            width: 800.0,
            height: 600.0,
        };
        let drawn = geometry.screen_path(Line::Victoria, &a, &b, &viewport);
        let ends = (viewport.to_screen(path[0]), viewport.to_screen(path[200]));
        (drawn, ends)
    };
    let (far, far_ends) = at_zoom(10.0);
    let (near, near_ends) = at_zoom(17.0);
    assert!(far.len() < near.len(), "{} vs {}", far.len(), near.len());
    assert_eq!(far.len(), 2, "1 m wobbles vanish at zoom 10");
    for (simplified, (first, last)) in [(far, far_ends), (near, near_ends)] {
        assert_eq!(simplified.first(), Some(&first));
        assert_eq!(simplified.last(), Some(&last));
    }
}

#[test]
fn a_screen_path_runs_the_way_it_was_asked_for() {
    let (network, _) = two_stations();
    let geometry = Geometry::new(network);
    let viewport = Viewport {
        center: ORIGIN,
        zoom: 14.0,
        width: 800.0,
        height: 600.0,
    };
    let (a, b) = (StationId::new("A"), StationId::new("B"));
    let forward = geometry.screen_path(Line::Victoria, &a, &b, &viewport);
    let mut backward = geometry.screen_path(Line::Victoria, &b, &a, &viewport);
    backward.reverse();
    assert_eq!(forward, backward);
    assert!(forward[0].x < forward[1].x, "A is west of B");
}
