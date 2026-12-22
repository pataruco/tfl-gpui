//! Tests for building the network from TfL route sequences (milestones M1, M12a and M12b).

use std::path::{Path, PathBuf};

use tube_core::{
    LatLon, Line, Network, RouteSequence, Station, StationId, everyday_name, parse_line_strings,
    parse_route_sequence,
};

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

// --- The Elizabeth line and the Overground (M12) ---

/// The network of several lines' route sequences.
fn network_of(files: &[(Line, &str)]) -> Network {
    let routes: Vec<(Line, RouteSequence)> =
        files.iter().map(|&(line, f)| (line, fixture(f))).collect();
    Network::from_routes(&routes)
}

fn rail_network() -> Network {
    network_of(&[
        (Line::Elizabeth, "route_elizabeth_outbound.json"),
        (Line::Mildmay, "route_mildmay_inbound.json"),
        (Line::Mildmay, "route_mildmay_outbound.json"),
        (Line::Windrush, "route_windrush_outbound.json"),
        (Line::Northern, "route_northern_inbound.json"),
    ])
}

fn station<'a>(network: &'a Network, id: &str) -> &'a Station {
    network
        .station(&StationId::new(id))
        .unwrap_or_else(|| panic!("no station {id}"))
}

#[test]
fn rail_names_lose_their_suffix() {
    let network = rail_network();
    for s in network.stations() {
        assert!(
            !s.name.ends_with(" Rail Station") && !s.name.ends_with(" Underground Station"),
            "{}: {}",
            s.id,
            s.name
        );
    }
    assert_eq!(
        station(&network, "940GZZBPSUST").name,
        "Battersea Power Station"
    );
    assert_eq!(station(&network, "910GPADTON").name, "London Paddington");
    assert_eq!(station(&network, "910GPADTLL").name, "Paddington");
    assert_eq!(station(&network, "910GSTFD").name, "Stratford (London)");
    assert_eq!(station(&network, "9100NWCRELL1").name, "New Cross");
    assert_eq!(station(&network, "940GZZLUEUS").name, "Euston");
    assert_eq!(
        everyday_name("Burnham (Berks) Rail Station"),
        "Burnham (Berks)"
    );
    assert_eq!(everyday_name("Bank"), "Bank");
}

#[test]
fn stations_keep_their_hub() {
    let network = rail_network();
    let hub = |id: &str| station(&network, id).hub.clone();
    assert_eq!(hub("910GPADTLL").as_deref(), Some("HUBPAD"));
    assert_eq!(hub("910GPADTON").as_deref(), Some("HUBPAD"));
    assert_eq!(hub("940GZZLUEUS").as_deref(), Some("HUBEUS"));
    // A topMostParentId that isn't a hub (the station itself) gives none.
    assert_eq!(hub("9100NWCRELL1"), None);
    assert_eq!(hub("940GZZLUMDN"), None);
    let mut paddington: Vec<&str> = network
        .hub_of(&StationId::new("910GPADTLL"))
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    paddington.sort_unstable();
    assert_eq!(paddington, ["910GPADTLL", "910GPADTON"]);
    assert_eq!(network.hub_of(&StationId::new("940GZZLUMDN")).len(), 1);
    assert_eq!(
        network.hub_of(&StationId::new("nowhere")),
        Vec::<&Station>::new()
    );
}

#[test]
fn whitechapel_stays_two_stations_in_one_hub() {
    let network = rail_network();
    let (overground, elizabeth) = (
        station(&network, "910GWCHAPEL"),
        station(&network, "910GWCHAPXR"),
    );
    assert_eq!(overground.lines, [Line::Windrush]);
    assert_eq!(elizabeth.lines, [Line::Elizabeth]);
    assert_eq!(overground.hub, elizabeth.hub);
}

#[test]
fn clapham_junction_is_one_station() {
    // The Mildmay's sequences end at 910GCLPHMJC one way and start at 910GCLPHMJ1 the other.
    let network = rail_network();
    assert!(network.station(&StationId::new("910GCLPHMJC")).is_none());
    let clapham = station(&network, "910GCLPHMJ1");
    assert_eq!(clapham.name, "Clapham Junction");
    assert_eq!(clapham.lines, [Line::Mildmay, Line::Windrush]);
    assert_eq!(
        network
            .neighbours(Line::Mildmay, &clapham.id)
            .iter()
            .map(|id| station(&network, id.as_str()).name.as_str())
            .collect::<Vec<_>>(),
        ["Imperial Wharf"]
    );
    for edge in network.edges() {
        assert_ne!(edge.a.as_str(), "910GCLPHMJC");
        assert_ne!(edge.b.as_str(), "910GCLPHMJC");
    }
}

#[test]
fn mildmay_ends() {
    let network = network_of(&[
        (Line::Mildmay, "route_mildmay_inbound.json"),
        (Line::Mildmay, "route_mildmay_outbound.json"),
    ]);
    assert_eq!(
        ends(&network, Line::Mildmay),
        [
            "Clapham Junction",
            "Richmond (London)",
            "Stratford (London)"
        ]
    );
}

#[test]
fn arrivals_ids_resolve_per_line() {
    let network = rail_network();
    let resolve = |line: Line, id: &str| network.resolve(line, id).map(|s| s.id.as_str());
    // The Elizabeth line's arrivals use the Overground's Whitechapel id …
    assert_eq!(resolve(Line::Elizabeth, "910GWCHAPEL"), Some("910GWCHAPXR"));
    // … which is the Windrush's own station.
    assert_eq!(resolve(Line::Windrush, "910GWCHAPEL"), Some("910GWCHAPEL"));
    assert_eq!(resolve(Line::Elizabeth, "910GFRNDNLT"), Some("910GFRNDXR"));
    assert_eq!(resolve(Line::Elizabeth, "910GABWD"), Some("910GABWDXR"));
    assert_eq!(resolve(Line::Windrush, "910GNWCRELL"), Some("9100NWCRELL1"));
    assert_eq!(resolve(Line::Mildmay, "910GCLPHMJC"), Some("910GCLPHMJ1"));
    assert_eq!(resolve(Line::Mildmay, "910GCLPHMJ1"), Some("910GCLPHMJ1"));
    assert_eq!(resolve(Line::Northern, "940GZZLUEUS"), Some("940GZZLUEUS"));
    // Not a station of the line, even through an alias.
    assert_eq!(resolve(Line::Victoria, "910GWCHAPEL"), None);
    assert_eq!(resolve(Line::Mildmay, "910GWCHAPEL"), None);
    assert_eq!(resolve(Line::Elizabeth, "910GNOWHERE"), None);
    assert_eq!(Network::station_alias("910GWCHAPEL"), Some("910GWCHAPXR"));
    assert_eq!(Network::station_alias("910GWCHAPXR"), None);
    assert_eq!(Network::same_station("910GCLPHMJC"), "910GCLPHMJ1");
    assert_eq!(Network::same_station("910GSTFD"), "910GSTFD");
}

// --- The DLR (M12b) ---

fn dlr_network() -> Network {
    network_from(
        Line::Dlr,
        &["route_dlr_inbound.json", "route_dlr_outbound.json"],
    )
}

#[test]
fn dlr_route_has_45_stations_and_6_ends() {
    let network = dlr_network();
    assert_eq!((network.stations().len(), network.edges().len()), (45, 47));
    assert_eq!(
        ends(&network, Line::Dlr),
        [
            "Bank",
            "Beckton",
            "Lewisham",
            "Stratford International",
            "Tower Gateway",
            "Woolwich Arsenal"
        ]
    );
    // Stratford is a through station of the Stratford International branch, and Poplar and
    // Canning Town are junctions.
    let neighbours = |id: &str| network.neighbours(Line::Dlr, &StationId::new(id)).len();
    assert_eq!(neighbours("940GZZDLSTD"), 3);
    assert_eq!(neighbours("940GZZDLPOP"), 4);
    assert_eq!(neighbours("940GZZDLCGT"), 4);
}

#[test]
fn dlr_names_lose_their_suffix() {
    let network = dlr_network();
    for s in network.stations() {
        assert!(!s.name.contains("DLR"), "{}: {}", s.id, s.name);
        assert!(s.id.as_str().starts_with("940GZZDL"), "{}", s.id);
    }
    assert_eq!(station(&network, "940GZZDLCAN").name, "Canary Wharf");
    assert_eq!(
        station(&network, "940GZZDLCUS").name,
        "Custom House (for ExCel)"
    );
    assert_eq!(
        station(&network, "940GZZDLCUT").name,
        "Cutty Sark (for Maritime Greenwich)"
    );
    assert_eq!(everyday_name("Stratford DLR Station"), "Stratford");
}

#[test]
fn dlr_stations_keep_their_hub() {
    let network = dlr_network();
    let hub = |id: &str| station(&network, id).hub.clone();
    assert_eq!(hub("940GZZDLBNK").as_deref(), Some("HUBBAN"));
    assert_eq!(hub("940GZZDLCAN").as_deref(), Some("HUBCAW"));
    assert_eq!(hub("940GZZDLSTD").as_deref(), Some("HUBSRA"));
    assert_eq!(hub("940GZZDLTWG").as_deref(), Some("HUBTOG"));
    // Its topMostParentId is the station itself: no hub.
    assert_eq!(hub("940GZZDLSIT"), None);
    assert_eq!(hub("940GZZDLPOP"), None);
}

#[test]
fn hubs_survive_saving() {
    let network = rail_network();
    let dir = std::env::temp_dir().join(format!("tube_core_hubs_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("network.json");
    network.save(&path).expect("save should work");
    let json = std::fs::read_to_string(&path).expect("readable");
    let again = Network::load(&path).expect("load should work");
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
    assert_eq!(again.stations(), network.stations());
    // Stations outside a hub store no `hub` key at all.
    let morden = json
        .lines()
        .find(|l| l.contains("940GZZLUMDN"))
        .expect("Morden is saved");
    assert!(!morden.contains("hub"), "{morden}");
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

#[test]
fn shared_platforms_are_one_station() {
    // M12: the Lioness stops at the Bakerloo's platforms from Queen's Park to Harrow &
    // Wealdstone, the Mildmay at the District's from Gunnersbury to Richmond.
    let network = committed_network();
    let lines = |id: &str| station(&network, id).lines.clone();
    assert_eq!(lines("940GZZLUKEN"), [Line::Bakerloo, Line::Lioness]);
    assert_eq!(lines("940GZZLUQPS"), [Line::Bakerloo, Line::Lioness]);
    assert_eq!(
        lines("940GZZLUWJN"),
        [Line::Bakerloo, Line::Lioness, Line::Mildmay]
    );
    assert_eq!(lines("940GZZLURMD"), [Line::District, Line::Mildmay]);
    for gone in [
        "910GKTON",
        "910GQPRK",
        "910GWLSDJHL",
        "910GRICHMND",
        "910GCLPHMJC",
    ] {
        assert!(network.station(&StationId::new(gone)).is_none(), "{gone}");
    }
    let resolve = |line: Line, id: &str| network.resolve(line, id).map(|s| s.id.as_str());
    assert_eq!(resolve(Line::Lioness, "910GKTON"), Some("940GZZLUKEN"));
    assert_eq!(resolve(Line::Mildmay, "910GWLSDJHL"), Some("940GZZLUWJN"));
    assert_eq!(station(&network, "940GZZLUQPS").name, "Queen's Park");
}

#[test]
fn core_platforms_name_the_core_station() {
    // Elizabeth line platforms A and B listed under a main-line terminus id.
    let network = committed_network();
    assert_eq!(
        Network::core_platform("910GPADTON", Some("B")),
        Some("910GPADTLL")
    );
    assert_eq!(
        Network::core_platform("910GLIVST", Some("A")),
        Some("910GLIVSTLL")
    );
    // The termini's own platforms, and other stations' A and B, stay as they are.
    assert_eq!(
        Network::core_platform("910GLIVST", Some("Platform 8")),
        None
    );
    assert_eq!(Network::core_platform("910GLIVST", None), None);
    assert_eq!(Network::core_platform("910GSTFD", Some("A")), None);
    for id in ["910GPADTLL", "910GLIVSTLL", "910GPADTON", "910GLIVST"] {
        assert!(
            station(&network, id).lines.contains(&Line::Elizabeth),
            "{id}"
        );
    }
}

#[test]
fn interchanges_across_modes_stay_apart() {
    let network = committed_network();
    let ids = |hub: &str| -> Vec<&str> {
        let mut ids: Vec<&str> = network
            .stations()
            .iter()
            .filter(|s| s.hub.as_deref() == Some(hub))
            .map(|s| s.id.as_str())
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(ids("HUBSRA"), ["910GSTFD", "940GZZDLSTD", "940GZZLUSTD"]);
    assert_eq!(ids("HUBCAW"), ["910GCANWHRF", "940GZZDLCAN", "940GZZLUCYF"]);
    assert_eq!(ids("HUBBAN"), ["940GZZDLBNK", "940GZZLUBNK"]);
    // Tower Gateway is a complex of its own, apart from the Tube's Tower Hill.
    assert_eq!(ids("HUBTOG"), ["940GZZDLTWG"]);
    assert_eq!(station(&network, "940GZZLUTWH").hub, None);
    // The DLR shares no station with another line.
    for s in network.stations() {
        if s.lines.contains(&Line::Dlr) {
            assert_eq!(s.lines, [Line::Dlr], "{}", s.id);
        }
    }
    assert_eq!(
        ids("HUBPAD"),
        ["910GPADTLL", "910GPADTON", "940GZZLUPAC", "940GZZLUPAH"]
    );
    assert_eq!(ids("HUBZWL"), ["910GWCHAPEL", "910GWCHAPXR", "940GZZLUWPL"]);
    // Near each other but not one complex.
    assert_eq!(station(&network, "910GWOLWXR").hub, None);
}

#[test]
fn hub_lines_cover_the_whole_complex() {
    let network = committed_network();
    let lines = |id: &str| network.hub_lines(&StationId::new(id));
    let liverpool_street = [
        Line::Central,
        Line::Circle,
        Line::HammersmithCity,
        Line::Metropolitan,
        Line::Elizabeth,
        Line::Weaver,
    ];
    // The same from any of the complex's three stations.
    for id in ["940GZZLULVT", "910GLIVSTLL", "910GLIVST"] {
        assert_eq!(lines(id), liverpool_street, "{id}");
    }
    assert_eq!(
        lines("910GWCHAPEL"),
        [
            Line::District,
            Line::HammersmithCity,
            Line::Elizabeth,
            Line::Windrush
        ]
    );
    // No hub: the station's own lines.
    assert_eq!(lines("940GZZLUMDN"), [Line::Northern]);
    assert_eq!(lines("nowhere"), []);
}

#[test]
fn hubs_group_the_complexes() {
    let network = committed_network();
    let hubs = network.hubs();
    let ids = |hub: &str| -> Vec<&str> { hubs[hub].iter().map(|s| s.id.as_str()).collect() };
    let mut whitechapel = ids("HUBZWL");
    whitechapel.sort_unstable();
    assert_eq!(whitechapel, ["910GWCHAPEL", "910GWCHAPXR", "940GZZLUWPL"]);
    // Every station with a hub is in exactly that hub's list.
    let listed: usize = hubs.values().map(Vec::len).sum();
    let with_hub = network
        .stations()
        .iter()
        .filter(|s| s.hub.is_some())
        .count();
    assert_eq!(listed, with_hub);
    // M12b: 30 complexes join two or more stations (Paddington four; Liverpool Street,
    // Whitechapel, Canary Wharf and Stratford three); the Tube's Hammersmith pair is one of
    // them. M12a had 25; the DLR adds Bank, Canning Town, Custom House, Shadwell and West Ham.
    let shared: Vec<&str> = hubs
        .iter()
        .filter(|(_, s)| s.len() >= 2)
        .map(|(h, _)| *h)
        .collect();
    assert_eq!(shared.len(), 30, "{shared:?}");
    assert!(shared.contains(&"HUBBAN"));
    assert!(shared.contains(&"HUBHMS"));
}

#[test]
fn committed_counts() {
    // M12a: 272 Tube stations plus 153 Elizabeth line and Overground ids, less the 14 that
    // name the same platforms as another station; 379 Tube edges and 153 new ones. M12b adds
    // the DLR's 45 stations and 47 edges.
    let network = committed_network();
    assert_eq!(
        (network.stations().len(), network.edges().len()),
        (456, 579)
    );
    let dlr_stations = network
        .stations()
        .iter()
        .filter(|s| s.lines.contains(&Line::Dlr))
        .count();
    assert_eq!(dlr_stations, 45);
    assert_eq!(
        network
            .edges()
            .iter()
            .filter(|e| e.line == Line::Dlr)
            .count(),
        47
    );
}
