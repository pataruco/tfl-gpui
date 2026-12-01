//! Tests for building the Tube network from TfL route sequences (milestone M1).

use std::path::{Path, PathBuf};

use tube_core::{LatLon, Line, Network, RouteSequence, parse_line_strings, parse_route_sequence};

fn fixture(name: &str) -> RouteSequence {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let json = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("fixture {} should be readable: {e}", path.display()));
    parse_route_sequence(&json)
        .unwrap_or_else(|e| panic!("fixture {} should parse: {e}", path.display()))
}

fn network_from(line: Line, files: &[&str]) -> Network {
    let routes: Vec<(Line, RouteSequence)> = files.iter().map(|f| (line, fixture(f))).collect();
    Network::from_routes(&routes)
}

/// Names of the stations at the ends of a line: those with exactly one neighbour on it.
fn ends(network: &Network, line: Line) -> Vec<String> {
    let mut names: Vec<String> = network
        .stations()
        .iter()
        .filter(|s| network.neighbours(line, &s.id).len() == 1)
        .map(|s| s.name.clone())
        .collect();
    names.sort();
    names
}

#[test]
fn parses_line_strings() {
    let polylines = parse_line_strings("[[[-0.114888,51.462618],[-0.122644,51.472184]]]")
        .expect("valid lineStrings should parse");
    assert_eq!(polylines.len(), 1);
    assert_eq!(polylines[0].len(), 2);
    assert_eq!(
        polylines[0][0],
        LatLon {
            lat: 51.462_618,
            lon: -0.114_888
        }
    );
}

#[test]
fn rejects_malformed_line_strings() {
    let error = parse_line_strings("[[[-0.11,").expect_err("truncated JSON should fail");
    assert!(error.is_json());
}

#[test]
fn victoria_route_has_16_stations() {
    let network = network_from(Line::Victoria, &["route_victoria_outbound.json"]);
    assert_eq!(network.stations().len(), 16);
    assert_eq!(
        ends(&network, Line::Victoria),
        ["Brixton", "Walthamstow Central"]
    );
}

#[test]
fn northern_route_has_52_stations() {
    let network = network_from(
        Line::Northern,
        &[
            "route_northern_inbound.json",
            "route_northern_outbound.json",
        ],
    );
    assert_eq!(network.stations().len(), 52);
}

#[test]
fn no_hub_ids() {
    let files = [
        "route_victoria_inbound.json",
        "route_victoria_outbound.json",
        "route_northern_inbound.json",
        "route_northern_outbound.json",
    ];
    for file in files {
        let network = network_from(Line::Northern, &[file]);
        for station in network.stations() {
            assert!(
                !station.id.as_str().starts_with("HUB"),
                "{file}: hub id {}",
                station.id
            );
        }
    }
}

#[test]
fn kennington_branches() {
    let network = network_from(
        Line::Northern,
        &[
            "route_northern_inbound.json",
            "route_northern_outbound.json",
        ],
    );
    let kennington = network
        .stations()
        .iter()
        .find(|s| s.name == "Kennington")
        .expect("Kennington should be on the Northern line");
    let mut neighbours: Vec<&str> = network
        .neighbours(Line::Northern, &kennington.id)
        .iter()
        .map(|id| {
            network
                .station(id)
                .expect("neighbours are known stations")
                .name
                .as_str()
        })
        .collect();
    neighbours.sort_unstable();
    assert_eq!(
        neighbours,
        ["Elephant & Castle", "Nine Elms", "Oval", "Waterloo"]
    );
}

#[test]
fn paths_run_in_the_requested_direction() {
    let network = network_from(Line::Victoria, &["route_victoria_outbound.json"]);
    let edge = &network.edges()[0];
    let forward = network
        .path(Line::Victoria, &edge.a, &edge.b)
        .expect("edge exists");
    let backward = network
        .path(Line::Victoria, &edge.b, &edge.a)
        .expect("edge exists");
    assert_eq!(forward.len(), 2);
    assert_eq!(forward.iter().rev().copied().collect::<Vec<_>>(), backward);
}

// --- Invariants of the committed `data/network.json` (plan step 7) ---

fn committed_network() -> Network {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json should load; run build_network first")
}

#[test]
fn every_station_has_a_line() {
    let network = committed_network();
    for station in network.stations() {
        assert!(!station.lines.is_empty(), "{} has no line", station.name);
    }
}

#[test]
fn every_line_has_edges() {
    let network = committed_network();
    for line in Line::ALL {
        assert!(
            network.edges().iter().any(|e| e.line == line),
            "{line} has no edges"
        );
    }
}

#[test]
fn split_stations_stay_split() {
    let network = committed_network();
    let count = |prefix: &str| {
        network
            .stations()
            .iter()
            .filter(|s| s.name.starts_with(prefix))
            .count()
    };
    assert_eq!(count("Edgware Road"), 2);
    assert_eq!(count("Hammersmith"), 2);
}

#[test]
fn bounds_cover_greater_london() {
    let (sw, ne) = committed_network().bounds().expect("network has stations");
    // Amersham and Chesham in the north-west, Upminster in the east, Morden in the south.
    assert!(sw.lon < -0.6 && ne.lon > 0.25, "west–east {sw} … {ne}");
    assert!(sw.lat < 51.41 && ne.lat > 51.70, "south–north {sw} … {ne}");
}

#[test]
fn parse_matches_load() {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    let json = std::fs::read_to_string(&path).expect("network.json is readable");
    let parsed = Network::parse(&json).expect("network.json parses");
    assert_eq!(
        parsed.stations().len(),
        committed_network().stations().len()
    );
}

#[test]
fn round_trips_through_json() {
    let network = committed_network();
    let dir = std::env::temp_dir().join(format!("tube_core_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("network.json");
    network.save(&path).expect("save should work");
    let again = Network::load(&path).expect("load should work");
    assert_eq!(again.stations().len(), network.stations().len());
    assert_eq!(again.edges().len(), network.edges().len());
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}
