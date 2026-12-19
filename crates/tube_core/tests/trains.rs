//! Tests for turning TfL predictions into placed trains (milestone M4).

use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use tube_core::{
    Geometry, Line, LiveState, LiveStatus, Location, NameIndex, Network, Prediction, ScreenPx,
    StationId, Stop, Train, Viewport, group_trains, parse_location, parse_predictions, place,
    point_along, progress_after_leaving, progress_between,
};

const GREEN_PARK: &str = "940GZZLUGPK";
const OXFORD_CIRCUS: &str = "940GZZLUOXC";
const WARREN_STREET: &str = "940GZZLUWRR";

fn now() -> Timestamp {
    "2026-12-01T12:00:00Z".parse().expect("valid timestamp")
}

fn at(seconds: i64) -> Timestamp {
    now() + SignedDuration::from_secs(seconds)
}

fn network() -> Network {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json should load")
}

/// A prediction with only the fields grouping and placement look at.
struct P<'a> {
    vehicle: &'a str,
    naptan: &'a str,
    station: &'a str,
    eta: i64,
    destination: &'a str,
    location: &'a str,
    line: &'a str,
}

impl P<'_> {
    fn build(&self, id: usize) -> Prediction {
        Prediction {
            id: format!("p{id}"),
            vehicle_id: self.vehicle.to_owned(),
            naptan_id: self.naptan.to_owned(),
            station_name: format!("{} Underground Station", self.station),
            line_id: self.line.to_owned(),
            platform_name: None,
            destination_naptan_id: None,
            destination_name: Some(format!("{} Underground Station", self.destination)),
            towards: None,
            current_location: self.location.to_owned(),
            expected_arrival: at(self.eta),
        }
    }
}

fn predictions(records: &[P<'_>]) -> Vec<Prediction> {
    records
        .iter()
        .enumerate()
        .map(|(i, p)| p.build(i))
        .collect()
}

fn fixture(name: &str) -> Vec<Prediction> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let json = std::fs::read_to_string(&path).expect("fixture readable");
    parse_predictions(&json).expect("fixture parses")
}

// --- Grouping ---

#[test]
fn same_000_train_merges() {
    let records = [
        ("940GZZLUPNR", "Pinner", 60),
        ("940GZZLUNHA", "North Harrow", 180),
        ("940GZZLUHOH", "Harrow-on-the-Hill", 300),
    ]
    .map(|(naptan, station, eta)| P {
        vehicle: "000",
        naptan,
        station,
        eta,
        destination: "Chesham",
        location: "Approaching Pinner",
        line: "metropolitan",
    });
    let trains = group_trains(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].timeline.len(), 3);
}

#[test]
fn zero_id_in_two_places_splits() {
    let records = [
        P {
            vehicle: "000",
            naptan: "940GZZLUPNR",
            station: "Pinner",
            eta: 60,
            destination: "Chesham",
            location: "Approaching Pinner",
            line: "metropolitan",
        },
        P {
            vehicle: "000",
            naptan: "940GZZLUWYP",
            station: "Wembley Park",
            eta: 90,
            destination: "Aldgate",
            location: "Between Preston Road and Wembley Park",
            line: "metropolitan",
        },
    ];
    assert_eq!(group_trains(&predictions(&records)).len(), 2);
}

#[test]
fn shared_id_two_trains() {
    // One id on two Upminster-bound trains: each lists the stations ahead of it, so both list
    // Embankment, minutes apart. Same station twice, far apart in time = two trains.
    let stop = |naptan, station, eta, location| P {
        vehicle: "010",
        naptan,
        station,
        eta,
        destination: "Upminster",
        location,
        line: "district",
    };
    let records = [
        stop("940GZZLUWSM", "Westminster", 20, "At Westminster"),
        stop("940GZZLUEMB", "Embankment", 140, "At Westminster"),
        stop(
            "940GZZLUTNG",
            "Turnham Green",
            60,
            "Between Gunnersbury and Turnham Green",
        ),
        stop(
            "940GZZLUEMB",
            "Embankment",
            1500,
            "Between Gunnersbury and Turnham Green",
        ),
    ];
    let trains = group_trains(&predictions(&records));
    assert_eq!(trains.len(), 2);
    assert!(trains.iter().all(|t| t.timeline.len() == 2));
}

#[test]
fn same_train_with_mixed_location_text_merges() {
    // Real pattern (Victoria train 212): later stops carry older location text.
    let stop = |naptan, station, eta, location| P {
        vehicle: "212",
        naptan,
        station,
        eta,
        destination: "Brixton",
        location,
        line: "victoria",
    };
    let records = [
        stop("940GZZLUEUS", "Euston", 60, "Approaching Euston"),
        stop(
            "940GZZLUWRR",
            "Warren Street",
            180,
            "Left Kings Cross St. Pancras",
        ),
        stop(
            "940GZZLUOXC",
            "Oxford Circus",
            300,
            "Left Kings Cross St. Pancras",
        ),
    ];
    let trains = group_trains(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].timeline.len(), 3);
    assert_eq!(
        trains[0].location,
        Location::Approaching("Euston".to_owned())
    );
}

#[test]
fn cross_listed_counts_once() {
    let record = |line| P {
        vehicle: "123",
        naptan: "940GZZLUBST",
        station: "Baker Street",
        eta: 45,
        destination: "Hammersmith",
        location: "Between Great Portland Street and Baker Street",
        line,
    };
    let trains = group_trains(&predictions(&[
        record("hammersmith-city"),
        record("circle"),
    ]));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].timeline.len(), 1);
}

#[test]
fn near_duplicate_merges() {
    let records = [
        P {
            vehicle: "075",
            naptan: "940GZZLUSFS",
            station: "Southfields",
            eta: 100,
            destination: "Wimbledon",
            location: "Between East Putney and Southfields",
            line: "district",
        },
        P {
            vehicle: "075",
            naptan: "940GZZLUSFS",
            station: "Southfields",
            eta: 130,
            destination: "Wimbledon",
            location: "Approaching Southfields",
            line: "district",
        },
    ];
    let trains = group_trains(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(
        trains[0].location,
        Location::Between("East Putney".to_owned(), "Southfields".to_owned())
    );
}

#[test]
fn terminus_platform_duplicates() {
    let record = |platform: &str| {
        let mut p = P {
            vehicle: "217",
            naptan: "940GZZLUBXN",
            station: "Brixton",
            eta: 319,
            destination: "Brixton",
            location: "Between Stockwell and Brixton",
            line: "victoria",
        }
        .build(0);
        p.id = format!("brixton-{platform}");
        p.platform_name = Some(format!("Southbound - Platform {platform}"));
        p
    };
    let trains = group_trains(&[record("1"), record("2")]);
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].timeline.len(), 1);
}

#[test]
fn line_is_majority() {
    let stop = |naptan, station, eta, line| P {
        vehicle: "321",
        naptan,
        station,
        eta,
        destination: "Edgware Road",
        location: "Between Aldgate and Liverpool Street",
        line,
    };
    let records = [
        stop("940GZZLULVT", "Liverpool Street", 30, "circle"),
        stop("940GZZLULVT", "Liverpool Street", 30, "hammersmith-city"),
        stop("940GZZLUMGT", "Moorgate", 150, "circle"),
        stop("940GZZLUBBN", "Barbican", 250, "circle"),
    ];
    let trains = group_trains(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].line, Line::Circle);
}

#[test]
fn victoria_fixture_smoke() {
    let records = fixture("arrivals_victoria.json");
    let trains = group_trains(&records);
    assert!(!trains.is_empty() && trains.len() < records.len());
    for train in &trains {
        let mut stations: Vec<&StationId> = train.timeline.iter().map(|s| &s.station).collect();
        let total = stations.len();
        stations.sort();
        stations.dedup();
        assert_eq!(
            stations.len(),
            total,
            "{} lists a station twice",
            train.vehicle_id
        );
        assert!(train.timeline.windows(2).all(|w| w[0].eta <= w[1].eta));
    }
    // On the Victoria line train ids are reliable: each should be one train, not several.
    let mut ids: Vec<&str> = trains.iter().map(|t| t.vehicle_id.as_str()).collect();
    ids.sort_unstable();
    let total = ids.len();
    ids.dedup();
    assert_eq!(
        total,
        ids.len(),
        "a Victoria train id was split into several trains"
    );
}

#[test]
fn fixture_names_all_resolve() {
    let network = network();
    let names = NameIndex::new(&network);
    let mut missing = Vec::new();
    for file in [
        "arrivals_victoria.json",
        "arrivals_circle.json",
        "arrivals_district.json",
        "arrivals_hammersmith-city.json",
        "arrivals_metropolitan.json",
    ] {
        for record in fixture(file) {
            let Some(line) = Line::from_id(&record.line_id) else {
                continue;
            };
            let mentioned = match parse_location(&record.current_location) {
                Location::At(a) | Location::Approaching(a) | Location::Left(a) => vec![a],
                Location::Between(a, b) => vec![a, b],
                Location::AtPlatform | Location::Siding | Location::Unknown => vec![],
            };
            for name in mentioned {
                if names.resolve(&name, line).is_none() {
                    missing.push(format!("{name} ({line})"));
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "unresolved names: {missing:#?}");
}

// --- Placement ---

fn victoria_train(location: &str, stops: &[(&str, i64)]) -> Train {
    Train {
        line: Line::Victoria,
        vehicle_id: "201".to_owned(),
        destination: Some("Walthamstow Central".to_owned()),
        location: parse_location(location),
        prediction_ids: vec!["p0".to_owned()],
        timeline: stops
            .iter()
            .map(|&(id, eta)| Stop {
                station: StationId::new(id),
                eta: at(eta),
            })
            .collect(),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 0.001
}

#[test]
fn between_progress() {
    for (tts, expected) in [(0.0, 1.0), (60.0, 0.667), (150.0, 0.167), (200.0, 0.130)] {
        assert!(close(progress_between(tts), expected), "tts {tts}");
    }
}

#[test]
fn left_progress() {
    for (tts, expected) in [(0.0, 1.0), (30.0, 0.5), (90.0, 0.25)] {
        assert!(close(progress_after_leaving(tts), expected), "tts {tts}");
    }
}

#[test]
fn place_between() {
    let (network, train) = (
        network(),
        victoria_train(
            "Between Green Park and Oxford Circus",
            &[(OXFORD_CIRCUS, 60)],
        ),
    );
    let pos = place(&train, &network, &NameIndex::new(&network), now()).expect("placed");
    assert_eq!(
        (pos.from.as_str(), pos.to.as_str()),
        (GREEN_PARK, OXFORD_CIRCUS)
    );
    assert!(close(pos.progress, 0.667), "{}", pos.progress);
}

#[test]
fn place_at_platform() {
    let network = network();
    let train = victoria_train("At Platform", &[(OXFORD_CIRCUS, 0), (WARREN_STREET, 120)]);
    let pos = place(&train, &network, &NameIndex::new(&network), now()).expect("placed");
    assert_eq!(pos.to.as_str(), OXFORD_CIRCUS);
    assert!(close(pos.progress, 1.0));
}

#[test]
fn place_left() {
    let network = network();
    let train = victoria_train("Left Green Park", &[(OXFORD_CIRCUS, 90)]);
    let pos = place(&train, &network, &NameIndex::new(&network), now()).expect("placed");
    assert_eq!(
        (pos.from.as_str(), pos.to.as_str()),
        (GREEN_PARK, OXFORD_CIRCUS)
    );
    assert!(close(pos.progress, 0.25));
}

#[test]
fn siding_is_hidden() {
    let network = network();
    let train = victoria_train("Northumberland Park Sidings", &[(OXFORD_CIRCUS, 90)]);
    assert!(place(&train, &network, &NameIndex::new(&network), now()).is_none());
}

#[test]
fn expired_prediction_sits_at_station() {
    let network = network();
    let train = victoria_train(
        "Between Green Park and Oxford Circus",
        &[(OXFORD_CIRCUS, -40)],
    );
    let pos = place(&train, &network, &NameIndex::new(&network), now()).expect("not hidden");
    assert_eq!(pos.to.as_str(), OXFORD_CIRCUS);
    assert!(close(pos.progress, 1.0));
}

#[test]
fn unknown_name_falls_back_to_time() {
    let network = network();
    let train = victoria_train(
        "Between Nowhere and Somewhere",
        &[(OXFORD_CIRCUS, 60), (WARREN_STREET, 180)],
    );
    let pos = place(&train, &network, &NameIndex::new(&network), now()).expect("placed");
    assert_eq!(
        (pos.from.as_str(), pos.to.as_str()),
        (GREEN_PARK, OXFORD_CIRCUS)
    );
    assert!(close(pos.progress, progress_between(60.0)));
}

// --- Live state ---

#[test]
fn waiting_before_first_data() {
    assert_eq!(LiveState::default().status(now()), LiveStatus::Waiting);
}

#[test]
fn empty_snapshot_means_no_trains() {
    let mut live = LiveState::default();
    live.apply(Ok(Vec::new()), now());
    assert_eq!(live.status(at(10)), LiveStatus::NoTrains);
}

#[test]
fn failure_keeps_last_snapshot() {
    let mut live = LiveState::default();
    live.apply(Ok(fixture("arrivals_victoria.json")), now());
    let count = live.predictions().len();
    live.apply(Err("timed out".to_owned()), at(30));
    assert_eq!(live.predictions().len(), count);
    assert_eq!(live.status(at(60)), LiveStatus::Fresh);
    assert_eq!(live.status(at(91)), LiveStatus::Stale);
    assert_eq!(live.last_error(), Some("timed out"));
}

// --- Paths ---

#[test]
fn point_along_by_distance() {
    let path = [
        ScreenPx { x: 0.0, y: 0.0 },
        ScreenPx { x: 10.0, y: 0.0 },
        ScreenPx { x: 10.0, y: 30.0 },
    ];
    let p = point_along(&path, 0.5);
    assert!(close(p.x, 10.0) && close(p.y, 10.0), "{p:?}");
    let start = point_along(&path, 0.0);
    let end = point_along(&path, 1.0);
    assert!(close(start.x, 0.0) && close(end.y, 30.0));
}

#[test]
fn screen_path_reverses() {
    let geometry = Geometry::new(network());
    let (sw, ne) = geometry.network().bounds().expect("bounds");
    let viewport = Viewport::fit(sw, ne, 1200.0, 800.0);
    let (a, b) = (StationId::new(GREEN_PARK), StationId::new(OXFORD_CIRCUS));
    let forward = geometry.screen_path(Line::Victoria, &a, &b, &viewport);
    let mut backward = geometry.screen_path(Line::Victoria, &b, &a, &viewport);
    backward.reverse();
    assert_eq!(forward, backward);
    // Curved since M6, so any number of points, but it starts and ends on the stations.
    let on_screen =
        |id: &StationId| viewport.to_screen(geometry.network().station(id).expect("station").pos);
    assert!(forward.len() >= 2);
    assert_eq!(forward[0], on_screen(&a));
    assert_eq!(forward[forward.len() - 1], on_screen(&b));
}

#[test]
fn most_fixture_trains_are_placed() {
    let network = network();
    let names = NameIndex::new(&network);
    let mut records = Vec::new();
    for line in [
        "victoria",
        "circle",
        "district",
        "hammersmith-city",
        "metropolitan",
    ] {
        records.extend(fixture(&format!("arrivals_{line}.json")));
    }
    // The capture time: the earliest arrival in the snapshot is within seconds of it.
    let captured = records
        .iter()
        .map(|p| p.expected_arrival)
        .min()
        .expect("fixtures have records");
    let trains = group_trains(&records);
    let in_service: Vec<&Train> = trains
        .iter()
        .filter(|t| t.location != Location::Siding)
        .collect();
    let placed = in_service
        .iter()
        .filter(|t| place(t, &network, &names, captured).is_some())
        .count();
    println!("{placed} of {} in-service trains placed", in_service.len());
    assert!(
        placed * 100 >= in_service.len() * 95,
        "{placed}/{}",
        in_service.len()
    );
}

// M9: the stop a hover tooltip names, and its countdown.

#[test]
fn next_stop_is_first_not_yet_reached() {
    let train = victoria_train(
        "Between Green Park and Oxford Circus",
        &[(GREEN_PARK, -40), (OXFORD_CIRCUS, 90), (WARREN_STREET, 210)],
    );
    let next = train.next_stop(now()).expect("a next stop");
    assert_eq!(next.station.as_str(), OXFORD_CIRCUS);
    // Exactly on time still counts as next: it's "due", not gone.
    let next = train.next_stop(at(90)).expect("a next stop");
    assert_eq!(next.station.as_str(), OXFORD_CIRCUS);
    // Between polls the answer moves on with the clock.
    let next = train.next_stop(at(91)).expect("a next stop");
    assert_eq!(next.station.as_str(), WARREN_STREET);
}

#[test]
fn next_stop_when_data_is_stale_is_the_last() {
    let train = victoria_train(
        "At Oxford Circus",
        &[(OXFORD_CIRCUS, 0), (WARREN_STREET, 120)],
    );
    let next = train.next_stop(at(600)).expect("a next stop");
    assert_eq!(next.station.as_str(), WARREN_STREET);
}

#[test]
fn next_stop_empty_timeline() {
    let train = victoria_train("At Oxford Circus", &[]);
    assert_eq!(train.next_stop(now()), None);
}
