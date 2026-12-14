//! Checks on the committed data: `data/osm/routes.json` matched against `data/network.json`.
//!
//! Each test pins a case the M6 scouting found going wrong without one of the matching rules, so a
//! refreshed snapshot that breaks one shows up here, not on the map.

use std::path::Path;
use std::sync::LazyLock;

use tube_core::{
    EdgeReport, Fallback, Line, Network, OsmSnapshot, Outcome, StationId, Track, curve_network,
    distance_m,
};

struct Data {
    network: Network,
    reports: Vec<EdgeReport>,
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let network = Network::load(&data.join("network.json")).expect("data/network.json loads");
    let osm = OsmSnapshot::load(&data.join("osm/routes.json")).expect("data/osm/routes.json loads");
    let (network, reports) = curve_network(&network, &osm);
    Data { network, reports }
});

fn id(name: &str) -> StationId {
    DATA.network
        .stations()
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no station named {name}"))
        .id
        .clone()
}

fn outcome(line: Line, a: &str, b: &str) -> &'static Outcome {
    let (a, b) = (id(a), id(b));
    &DATA
        .reports
        .iter()
        .find(|r| r.line == line && ((r.a == a && r.b == b) || (r.a == b && r.b == a)))
        .unwrap_or_else(|| panic!("no {line} edge between those stations"))
        .outcome
}

fn ratio(line: Line, a: &str, b: &str) -> f64 {
    match outcome(line, a, b) {
        Outcome::Curved(curve) => curve.ratio,
        other @ Outcome::Straight(_) => panic!("{line} {a} – {b} should be curved, got {other:?}"),
    }
}

#[test]
fn the_committed_network_is_up_to_date_with_the_snapshot() {
    // Rebuilding from the committed files must reproduce the committed network exactly.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    let committed = Network::load(&path).expect("loads");
    assert_eq!(
        committed.edges(),
        DATA.network.edges(),
        "run build_network --offline"
    );
}

#[test]
fn nearly_every_edge_follows_the_track() {
    let straight: Vec<&EdgeReport> = DATA
        .reports
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Straight(_)))
        .collect();
    assert!(straight.len() <= 2, "straight edges: {straight:#?}");
}

#[test]
fn every_curve_starts_and_ends_on_its_stations() {
    for edge in DATA.network.edges() {
        let (a, b) = (
            DATA.network.station(&edge.a).expect("station").pos,
            DATA.network.station(&edge.b).expect("station").pos,
        );
        let (first, last) = (edge.path[0], edge.path[edge.path.len() - 1]);
        assert!(
            distance_m(first, a) < 0.01 && distance_m(last, b) < 0.01,
            "{edge:?}"
        );
    }
}

#[test]
fn no_curve_bends_sharply_onto_a_station() {
    for report in &DATA.reports {
        if let Outcome::Curved(curve) = &report.outcome {
            assert!(curve.end_turn_deg <= 90.0, "{report:?}");
        }
    }
}

#[test]
fn the_circle_line_is_cut_between_neighbouring_passes() {
    // Both Circle routes pass Edgware Road and Paddington twice; a wrong pair of passes gave
    // curves 20–33× the straight distance.
    let circle = [
        ("Edgware Road (Circle Line)", "Paddington"),
        (
            "Edgware Road (Circle Line)",
            "Paddington (H&C Line)-Underground",
        ),
        ("Paddington", "Bayswater"),
        ("Paddington (H&C Line)-Underground", "Royal Oak"),
    ];
    for (a, b) in circle {
        let r = ratio(Line::Circle, a, b);
        assert!(r < 1.3, "Circle {a} – {b}: ×{r:.2}");
    }
}

#[test]
fn camden_town_to_euston_takes_the_bank_branch() {
    // The Charing Cross branch also joins them, via Mornington Crescent. Mornington Crescent lies
    // almost on the straight line between them, so check the whole curve: the Bank branch swings
    // well away from the Charing Cross branch's track somewhere along the way.
    let path = |a: &str, b: &str| {
        DATA.network
            .path(Line::Northern, &id(a), &id(b))
            .expect("adjacent")
    };
    let charing_cross_branch = Track::new(
        [
            path("Camden Town", "Mornington Crescent"),
            path("Mornington Crescent", "Euston"),
        ]
        .concat(),
    );
    let furthest = path("Camden Town", "Euston")
        .into_iter()
        .filter_map(|p| charing_cross_branch.nearest(p))
        .map(|s| s.distance_m)
        .fold(0.0, f64::max);
    assert!(
        furthest > 150.0,
        "strays only {furthest:.0} m from the Charing Cross branch"
    );
}

#[test]
fn branch_edges_come_from_routes_that_serve_them() {
    let served = [
        (Line::Northern, "Camden Town", "Euston"),
        (Line::Central, "Roding Valley", "Woodford"),
        (Line::District, "Turnham Green", "Chiswick Park"),
    ];
    for (line, a, b) in served {
        assert!(
            matches!(outcome(line, a, b), Outcome::Curved(c) if c.served),
            "{line} {a} – {b}: {:?}",
            outcome(line, a, b)
        );
    }
}

#[test]
fn heathrow_terminal_5_snaps_to_the_end_of_its_track() {
    let result = outcome(
        Line::Piccadilly,
        "Heathrow Terminals 2 & 3",
        "Heathrow Terminal 5",
    );
    assert!(
        matches!(result, Outcome::Curved(c) if c.terminus),
        "{result:?}"
    );
}

#[test]
fn real_long_curves_are_kept() {
    // Heathrow's one-way loop through T4, and the Jubilee swinging past Regent's Park.
    let t4 = ratio(
        Line::Piccadilly,
        "Heathrow Terminal 4",
        "Heathrow Terminals 2 & 3",
    );
    assert!(t4 > 2.5, "T4 loop ×{t4:.2}");
    let jubilee = ratio(Line::Jubilee, "Bond Street", "Baker Street");
    assert!(jubilee > 1.6, "Jubilee ×{jubilee:.2}");
}

#[test]
fn charing_cross_to_embankment_is_too_short_to_curve() {
    // The Northern line's platforms are ~180 m from TfL's point for each station: most of a
    // 277 m curve would be invented.
    let result = outcome(Line::Northern, "Charing Cross", "Embankment");
    assert!(
        matches!(result, Outcome::Straight(Fallback::ShortEdge { .. })),
        "{result:?}"
    );
}

/// For each pair of lines sharing track (see [`Line::shares_track_with`]) between the same two
/// stations: the two lines, the station names, and how far apart their curves run at worst.
fn shared_curve_gaps() -> Vec<(Line, Line, String, String, f64)> {
    let network = &DATA.network;
    let name = |id: &StationId| {
        network
            .station(id)
            .map_or_else(String::new, |s| s.name.clone())
    };
    let edges = network.edges();
    edges
        .iter()
        .enumerate()
        .flat_map(|(i, e)| edges[i + 1..].iter().map(move |f| (e, f)))
        .filter(|(e, f)| {
            let same_pair = (e.a == f.a && e.b == f.b) || (e.a == f.b && e.b == f.a);
            same_pair && e.line.shares_track_with(f.line)
        })
        .map(|(e, f)| {
            let other = Track::new(f.path.clone());
            let worst = e
                .path
                .iter()
                .filter_map(|p| other.nearest(*p))
                .map(|s| s.distance_m)
                .fold(0.0, f64::max);
            (e.line, f.line, name(&e.a), name(&e.b), worst)
        })
        .collect()
}

/// `true` if `(a, b)` is `(x, y)` in either order.
fn is_pair<T: PartialEq + Copy>(a: T, b: T, x: T, y: T) -> bool {
    (a == x && b == y) || (a == y && b == x)
}

#[test]
fn circle_and_district_share_their_curve_from_edgware_road_to_paddington() {
    // The Circle's OSM routes miss the ways past Praed Street, so their cut ran along the H&C
    // alignment; the Circle now borrows the District's route there.
    let gap = shared_curve_gaps()
        .into_iter()
        .find(|(l, m, a, b, _)| {
            is_pair(*l, *m, Line::Circle, Line::District)
                && is_pair(
                    a.as_str(),
                    b.as_str(),
                    "Edgware Road (Circle Line)",
                    "Paddington",
                )
        })
        .expect("Circle and District both run Edgware Road – Paddington");
    assert!(gap.4 < 1.0, "{gap:?}");
}

#[test]
fn lines_sharing_track_run_close_enough_to_be_drawn_side_by_side() {
    // M7 bundles curves within its 30 m tolerance. The one known wider gap is real: Metropolitan
    // trains run into their own platforms at Baker Street, apart from the Circle and H&C.
    let apart: Vec<String> = shared_curve_gaps()
        .into_iter()
        .filter(|(_, _, a, b, worst)| {
            *worst > BUNDLE_TOL_M
                && !is_pair(
                    a.as_str(),
                    b.as_str(),
                    "Great Portland Street",
                    "Baker Street",
                )
        })
        .map(|(l, m, a, b, worst)| format!("{l} / {m} {a} – {b}: {worst:.0} m"))
        .collect();
    assert!(apart.is_empty(), "curves apart:\n{}", apart.join("\n"));
}

/// How far apart M7 lets two curves run and still draws them side by side as one corridor.
const BUNDLE_TOL_M: f64 = 30.0;
