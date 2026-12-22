//! Tests for turning TfL predictions into placed trains (milestone M4).

use std::path::Path;
use std::sync::LazyLock;

use jiff::{SignedDuration, Timestamp};
use tube_core::{
    Geometry, Line, LiveState, LiveStatus, Location, Mode, NameIndex, Network, Prediction,
    RAIL_HORIZON_S, ScreenPx, StationId, Stop, TRIP_GAP_S, Train, Viewport, arrivals_path,
    display_destination, everyday_name, group_trains, parse_location, parse_predictions, place,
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

/// The saved network, loaded once for the grouping tests.
static NETWORK: LazyLock<Network> = LazyLock::new(network);

fn group(predictions: &[Prediction]) -> Vec<Train> {
    group_trains(predictions, &NETWORK)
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
            time_to_station: Some(self.eta),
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
    let trains = group(&predictions(&records));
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
    assert_eq!(group(&predictions(&records)).len(), 2);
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
    let trains = group(&predictions(&records));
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
    let trains = group(&predictions(&records));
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
    let trains = group(&predictions(&[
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
    let trains = group(&predictions(&records));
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
    let trains = group(&[record("1"), record("2")]);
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
    let trains = group(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].line, Line::Circle);
}

#[test]
fn victoria_fixture_smoke() {
    let records = fixture("arrivals_victoria.json");
    let trains = group(&records);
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

// --- M12: the Elizabeth line and the Overground ---

/// `/Line/{all 18 lines}/Arrivals` (2026-12-22, DLR left out): every station and destination
/// id, station name and destination name of the Elizabeth line and the Overground, every
/// destination of every Tube line, whole trains only. 500 of the 8,448 predictions.
const ALL_LINES: &str = "arrivals_lines.json";

/// The capture time of a fixture: its earliest arrival is within seconds of it.
fn captured(records: &[Prediction]) -> Timestamp {
    records
        .iter()
        .map(|p| p.expected_arrival)
        .min()
        .expect("fixture has records")
}

/// An Elizabeth line or Overground prediction: blank location, as TfL sends them.
fn rail(line: &'static str, vehicle: &'static str, naptan: &'static str, eta: i64) -> P<'static> {
    P {
        vehicle,
        naptan,
        station: "Somewhere",
        eta,
        destination: "Shenfield",
        location: "",
        line,
    }
}

#[test]
fn one_arrivals_request_for_every_line() {
    let path = arrivals_path(&Line::ALL);
    assert_eq!(
        path,
        "/Line/bakerloo,central,circle,district,hammersmith-city,jubilee,metropolitan,northern,\
         piccadilly,victoria,waterloo-city,elizabeth,liberty,lioness,mildmay,suffragette,weaver,\
         windrush/Arrivals"
    );
}

#[test]
fn all_lines_fixture_has_every_line() {
    let records = fixture(ALL_LINES);
    for line in Line::ALL {
        assert!(
            records.iter().any(|p| p.line_id == line.id()),
            "no {line:?} predictions"
        );
    }
    assert!(records.iter().all(|p| Line::from_id(&p.line_id).is_some()));
}

#[test]
fn all_lines_fixture_ids_and_names_resolve() {
    let network = network();
    let names = NameIndex::new(&network);
    let mut missing = Vec::new();
    for p in fixture(ALL_LINES) {
        let line = Line::from_id(&p.line_id).expect("a known line");
        // The Elizabeth line and the Overground must find every id on the line itself, through
        // the alias table if need be. A Tube id may belong to another sub-surface line (TfL
        // lists some trains under the wrong one), but must be a station.
        let station = |id: &str| match network.resolve(line, id) {
            Some(s) => Some(s.id.clone()),
            None if line.mode() == Mode::Tube => {
                network.station(&StationId::new(id)).map(|s| s.id.clone())
            }
            None => None,
        };
        let here = station(&p.naptan_id);
        if here.is_none() {
            missing.push(format!("id {} ({line:?})", p.naptan_id));
        }
        if let Some(id) = p.destination_naptan_id.as_deref()
            && station(id).is_none()
        {
            missing.push(format!("destination id {id} ({line:?})"));
        }
        if line.mode() != Mode::Tube {
            // The name must find the very station the id does.
            let by_name = names.resolve(&p.station_name, line);
            if by_name.is_none() || by_name != here {
                missing.push(format!(
                    "name {} ({line:?}): {by_name:?}, id says {here:?}",
                    p.station_name
                ));
            }
        }
        if let Some(name) = p.destination_name.as_deref()
            && names.resolve(name, line).is_none()
        {
            missing.push(format!("destination {name} ({line:?})"));
        }
        for name in mentioned(&p.current_location) {
            if names.resolve(&name, line).is_none() {
                missing.push(format!("location {name} ({line:?})"));
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "unresolved: {missing:#?}");
}

#[test]
fn rail_destinations_read_as_everyday_names() {
    let mut shown: Vec<String> = fixture(ALL_LINES)
        .iter()
        .filter(|p| Line::from_id(&p.line_id).is_some_and(|l| l.mode() != Mode::Tube))
        .filter_map(|p| p.destination_name.as_deref())
        .filter_map(|name| display_destination(everyday_name(name)))
        .collect();
    shown.sort();
    shown.dedup();
    for name in &shown {
        assert!(
            !name.contains("Station") && !name.contains("(London)") && !name.starts_with("London "),
            "{name}"
        );
    }
    for name in [
        "Liverpool Street",
        "Euston",
        "New Cross",
        "Stratford",
        "Richmond",
    ] {
        assert!(shown.iter().any(|n| n == name), "{name} in {shown:?}");
    }
}

#[test]
fn rail_trains_one_per_vehicle() {
    let records = fixture(ALL_LINES);
    let trains = group_trains(&records, &NETWORK);
    let rail: Vec<&Train> = trains
        .iter()
        .filter(|t| t.line.mode() != Mode::Tube)
        .collect();
    let mut ids: Vec<&str> = rail.iter().map(|t| t.vehicle_id.as_str()).collect();
    ids.sort_unstable();
    let total = ids.len();
    ids.dedup();
    assert_eq!(
        total,
        ids.len(),
        "a rail vehicle was split into several trains"
    );
    // Every vehicle with a prediction inside the horizon is a train, and no other.
    let mut near: Vec<&str> = records
        .iter()
        .filter(|p| Line::from_id(&p.line_id).is_some_and(|l| l.mode() != Mode::Tube))
        .filter(|p| p.time_to_station.is_some_and(|t| t <= RAIL_HORIZON_S))
        .map(|p| p.vehicle_id.as_str())
        .collect();
    near.sort_unstable();
    near.dedup();
    assert_eq!(ids, near);
    // A Windrush train also listed under the Mildmay at Clapham Junction is one train.
    assert!(rail.iter().any(|t| t.vehicle_id == "202612228740154"));
}

#[test]
fn rail_timelines_stay_within_horizon_and_trip() {
    let records = fixture(ALL_LINES);
    let now = captured(&records);
    let trains = group_trains(&records, &NETWORK);
    let horizon = SignedDuration::from_secs(RAIL_HORIZON_S + 60);
    let mut cut = 0;
    for train in trains.iter().filter(|t| t.line.mode() != Mode::Tube) {
        assert!(
            train
                .timeline
                .iter()
                .all(|s| s.eta.duration_since(now) <= horizon),
            "{} reaches past the horizon",
            train.vehicle_id
        );
        for pair in train.timeline.windows(2) {
            let gap = pair[1].eta.duration_since(pair[0].eta).as_secs_f64();
            assert!(gap <= TRIP_GAP_S, "{} has a {gap} s gap", train.vehicle_id);
        }
        // Every stop is a station of the train's own line.
        for stop in &train.timeline {
            let station = NETWORK.station(&stop.station).expect("a network station");
            assert!(
                station.lines.contains(&train.line),
                "{} {}",
                train.vehicle_id,
                stop.station
            );
        }
        cut += usize::from(
            records
                .iter()
                .filter(|p| p.vehicle_id == train.vehicle_id)
                .filter(|p| p.time_to_station.is_some_and(|t| t <= RAIL_HORIZON_S))
                .count()
                > train.prediction_ids.len(),
        );
    }
    // The fixture keeps four Elizabeth line trains and one Suffragette train whose next trip
    // starts inside the horizon.
    println!("{cut} rail timelines cut at a gap");
    assert_eq!(cut, 5, "timelines cut at a gap");
}

#[test]
fn most_rail_trains_are_placed() {
    let names = NameIndex::new(&NETWORK);
    let records = fixture(ALL_LINES);
    let now = captured(&records);
    let rail: Vec<Train> = group_trains(&records, &NETWORK)
        .into_iter()
        .filter(|t| t.line.mode() != Mode::Tube)
        .collect();
    let placed = rail
        .iter()
        .filter(|t| place(t, &NETWORK, &names, now).is_some())
        .count();
    println!("{placed} of {} rail trains placed", rail.len());
    assert_eq!(rail.len(), 22, "rail trains in the fixture");
    assert_eq!(placed, rail.len(), "{placed}/{}", rail.len());
}

#[test]
fn rail_horizon_drops_far_predictions() {
    let records = [
        rail("elizabeth", "9001", "910GWCHAPXR", 60),
        rail("elizabeth", "9001", "910GSTFD", 300),
        // A train not yet set out: no stop within half an hour.
        rail("elizabeth", "9002", "910GSTFD", RAIL_HORIZON_S + 1),
        rail("elizabeth", "9002", "910GMRYLAND", RAIL_HORIZON_S + 120),
    ];
    let trains = group(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].vehicle_id, "9001");
    assert_eq!(trains[0].timeline.len(), 2);
}

#[test]
fn rail_timeline_ends_at_trip_gap() {
    let records = [
        rail("elizabeth", "9001", "910GWCHAPXR", 60),
        rail("elizabeth", "9001", "910GSTFD", 300),
        // The same train's next trip, 20 minutes later.
        rail("elizabeth", "9001", "910GMRYLAND", 1500),
    ];
    let trains = group(&predictions(&records));
    assert_eq!(trains.len(), 1);
    let stations: Vec<&str> = trains[0]
        .timeline
        .iter()
        .map(|s| s.station.as_str())
        .collect();
    assert_eq!(stations, ["910GWCHAPXR", "910GSTFD"]);
    assert_eq!(trains[0].prediction_ids, ["p0", "p1"]);
    // A gap of exactly 15 minutes is still one trip.
    let mut records = records;
    records[2].eta = 300 + 900;
    assert_eq!(group(&predictions(&records))[0].timeline.len(), 3);
}

#[test]
fn rail_ids_read_as_network_stations() {
    let records = [
        // The Elizabeth line's predictions at the Overground's Whitechapel id.
        rail("elizabeth", "9001", "910GWCHAPEL", 60),
        rail("elizabeth", "9001", "910GSTFD", 300),
        // The Lioness at Kenton, a station it shares with the Bakerloo.
        rail("lioness", "455", "910GKTON", 90),
    ];
    let mut predictions = predictions(&records);
    predictions[2].destination_naptan_id = Some("910GWATFJDC".to_owned());
    let trains = group(&predictions);
    let elizabeth = trains
        .iter()
        .find(|t| t.line == Line::Elizabeth)
        .expect("Elizabeth");
    let stations: Vec<&str> = elizabeth
        .timeline
        .iter()
        .map(|s| s.station.as_str())
        .collect();
    assert_eq!(stations, ["910GWCHAPXR", "910GSTFD"]);
    let lioness = trains
        .iter()
        .find(|t| t.line == Line::Lioness)
        .expect("Lioness");
    assert_eq!(lioness.timeline[0].station.as_str(), "940GZZLUKEN");
    let names = NameIndex::new(&NETWORK);
    for train in [elizabeth, lioness] {
        assert!(
            place(train, &NETWORK, &names, now()).is_some(),
            "{:?}",
            train.line
        );
    }
}

#[test]
fn windrush_new_cross_destinations_are_one() {
    // The Windrush gives New Cross as `910GNWCRELL`, its route as `9100NWCRELL1`.
    let mut predictions = predictions(&[
        P {
            vehicle: "7001",
            naptan: "910GSURREYQ",
            station: "Surrey Quays",
            eta: 60,
            destination: "New Cross",
            location: "",
            line: "windrush",
        },
        P {
            vehicle: "7001",
            naptan: "9100NWCRELL1",
            station: "New Cross",
            eta: 240,
            destination: "New Cross",
            location: "",
            line: "windrush",
        },
    ]);
    predictions[0].destination_naptan_id = Some("910GNWCRELL".to_owned());
    predictions[1].destination_naptan_id = Some("9100NWCRELL1".to_owned());
    assert_eq!(group(&predictions).len(), 1);
}

#[test]
fn tube_keeps_far_predictions_and_gaps() {
    // The horizon and the trip gap are for the Elizabeth line and the Overground only.
    let stop = |naptan, station, eta| P {
        vehicle: "212",
        naptan,
        station,
        eta,
        destination: "Brixton",
        location: "At Euston",
        line: "victoria",
    };
    let records = [
        stop("940GZZLUEUS", "Euston", 0),
        stop("940GZZLUWRR", "Warren Street", 1200),
        stop("940GZZLUOXC", "Oxford Circus", RAIL_HORIZON_S + 300),
    ];
    let trains = group(&predictions(&records));
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].timeline.len(), 3);
}

#[test]
fn tube_trains_ignore_the_other_modes() {
    // Grouping all 18 lines gives the same Tube trains as grouping the Tube alone.
    let records = fixture(ALL_LINES);
    let tube_only: Vec<Prediction> = records
        .iter()
        .filter(|p| Line::from_id(&p.line_id).is_some_and(|l| l.mode() == Mode::Tube))
        .cloned()
        .collect();
    let from_all: Vec<Train> = group_trains(&records, &NETWORK)
        .into_iter()
        .filter(|t| t.line.mode() == Mode::Tube)
        .collect();
    let alone = group_trains(&tube_only, &NETWORK);
    assert_eq!(from_all, alone);
    // And every Tube prediction is kept, however far ahead (one listed under two lines counts
    // once).
    let kept: usize = alone.iter().map(|t| t.prediction_ids.len()).sum();
    let mut distinct: Vec<(&str, &str, Timestamp)> = tube_only
        .iter()
        .map(|p| {
            (
                p.vehicle_id.as_str(),
                p.naptan_id.as_str(),
                p.expected_arrival,
            )
        })
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(kept, distinct.len());
}

/// The station names a location text mentions.
fn mentioned(text: &str) -> Vec<String> {
    match parse_location(text) {
        Location::At(a) | Location::Approaching(a) | Location::Left(a) => vec![a],
        Location::Between(a, b) => vec![a, b],
        Location::AtPlatform | Location::Siding | Location::Unknown => vec![],
    }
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
    let trains = group_trains(&records, &network);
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

#[test]
fn core_platforms_at_main_line_termini_are_the_core_station() {
    // TfL lists an Elizabeth line core train at Paddington under both `910GPADTON` and
    // `910GPADTLL`, platform B, same ETA. This one is heading west from Bond Street to
    // Maidenhead (via Ealing Broadway, not Acton Main Line).
    let names = NameIndex::new(&NETWORK);
    let records = fixture(ALL_LINES);
    let now = captured(&records);
    let trains = group_trains(&records, &NETWORK);
    let train = trains
        .iter()
        .find(|t| t.vehicle_id == "202612228720387")
        .expect("the Maidenhead train");
    let stations: Vec<&str> = train
        .timeline
        .iter()
        .map(|s| s.station.as_str())
        .take(2)
        .collect();
    assert_eq!(stations, ["910GPADTLL", "910GEALINGB"]);
    let pos = place(train, &NETWORK, &names, now).expect("placed");
    assert_eq!(
        (pos.from.as_str(), pos.to.as_str()),
        ("910GBONDST", "910GPADTLL")
    );
    // No Elizabeth line train in the fixture keeps a core platform under a terminus id.
    for train in trains.iter().filter(|t| t.line == Line::Elizabeth) {
        for stop in &train.timeline {
            assert!(
                !["910GPADTON", "910GLIVST"].contains(&stop.station.as_str()),
                "{} {:?}",
                train.vehicle_id,
                train.timeline
            );
        }
    }
}

#[test]
fn liverpool_street_core_platforms_merge() {
    // A westbound core train from Whitechapel, listed at both Liverpool Street ids.
    let mut records = predictions(&[
        rail("elizabeth", "9001", "910GLIVST", 60),
        rail("elizabeth", "9001", "910GLIVSTLL", 60),
        rail("elizabeth", "9001", "910GFRNDXR", 180),
        // A main-line train from the terminus's own platforms stays there.
        rail("elizabeth", "9002", "910GLIVST", 120),
    ]);
    records[0].platform_name = Some("A".to_owned());
    records[1].platform_name = Some("A".to_owned());
    records[3].platform_name = Some("Platform 16".to_owned());
    records[3].destination_name = Some("Shenfield Rail Station".to_owned());
    records[0..3]
        .iter_mut()
        .for_each(|p| p.destination_name = Some("Paddington Rail Station".to_owned()));
    let trains = group(&records);
    let core = trains
        .iter()
        .find(|t| t.vehicle_id == "9001")
        .expect("9001");
    let stations: Vec<&str> = core.timeline.iter().map(|s| s.station.as_str()).collect();
    assert_eq!(stations, ["910GLIVSTLL", "910GFRNDXR"]);
    let names = NameIndex::new(&NETWORK);
    let pos = place(core, &NETWORK, &names, now()).expect("placed");
    assert_eq!(
        (pos.from.as_str(), pos.to.as_str()),
        ("910GWCHAPXR", "910GLIVSTLL")
    );
    let main_line = trains
        .iter()
        .find(|t| t.vehicle_id == "9002")
        .expect("9002");
    assert_eq!(main_line.timeline[0].station.as_str(), "910GLIVST");
}

#[test]
fn windrush_keeps_its_line_at_clapham_junction() {
    // TfL lists a Windrush train's Clapham Junction arrival under the Mildmay too, at the
    // Mildmay's other id there. With only that stop left the vote is one each; the Windrush
    // stops at `910GCLPHMJ1` itself, so it wins.
    let mut records = predictions(&[
        rail("windrush", "7001", "910GCLPHMJ1", 300),
        rail("mildmay", "7001", "910GCLPHMJC", 300),
    ]);
    for p in &mut records {
        p.destination_naptan_id = Some("910GCLPHMJ1".to_owned());
    }
    let trains = group(&records);
    assert_eq!(trains.len(), 1);
    assert_eq!(trains[0].line, Line::Windrush);
    let names = NameIndex::new(&NETWORK);
    let pos = place(&trains[0], &NETWORK, &names, now()).expect("placed");
    assert_eq!(pos.line, Line::Windrush);
    assert_eq!(pos.to.as_str(), "910GCLPHMJ1");
}
