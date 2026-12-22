//! Tests for reading TfL's free-text train locations and station names (milestone M4).

use std::path::Path;

use tube_core::{Line, Location, NameIndex, Network, normalise, parse_location};

fn network() -> Network {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json should load")
}

fn text(s: &str) -> String {
    s.to_owned()
}

#[test]
fn parses_between() {
    assert_eq!(
        parse_location("Between Blackhorse Road and Tottenham Hale"),
        Location::Between(text("Blackhorse Road"), text("Tottenham Hale"))
    );
}

#[test]
fn parses_at_platform() {
    assert_eq!(parse_location("At Platform"), Location::AtPlatform);
}

#[test]
fn parses_at_station_platform() {
    assert_eq!(
        parse_location("At Oxford Circus Platform 3"),
        Location::At(text("Oxford Circus"))
    );
    assert_eq!(
        parse_location("Finchley Central Platform 3"),
        Location::At(text("Finchley Central"))
    );
}

#[test]
fn parses_approaching() {
    assert_eq!(
        parse_location("Approaching Finsbury Park"),
        Location::Approaching(text("Finsbury Park"))
    );
}

#[test]
fn parses_left_and_departed() {
    for raw in [
        "Left Euston",
        "Departed Euston",
        "Leaving Euston",
        "Departing Euston",
    ] {
        assert_eq!(parse_location(raw), Location::Left(text("Euston")), "{raw}");
    }
}

#[test]
fn parses_sidings() {
    assert_eq!(parse_location("Barking Sidings"), Location::Siding);
    assert_eq!(
        parse_location("Harrow on the Hill Siding"),
        Location::Siding
    );
}

#[test]
fn parses_other() {
    assert_eq!(parse_location(""), Location::Unknown);
    assert_eq!(parse_location("Kennington Loop"), Location::Unknown);
    assert_eq!(parse_location("North of Regents Park"), Location::Unknown);
}

#[test]
fn tolerates_extra_spaces() {
    assert_eq!(
        parse_location("  Between  Euston and   Warren Street "),
        Location::Between(text("Euston"), text("Warren Street"))
    );
}

#[test]
fn normalise_matches_variants() {
    assert_eq!(
        normalise("King's Cross St. Pancras Underground Station"),
        normalise("Kings Cross St. Pancras")
    );
    assert_eq!(normalise("Earl's Court"), normalise("Earls Court"));
    assert_eq!(
        normalise("Elephant & Castle"),
        normalise("Elephant and Castle")
    );
    // M12: the Elizabeth line's and the Overground's names.
    assert_eq!(normalise("Shepherds Bush Rail Station"), "shepherds bush");
    assert_eq!(normalise("Shepherd's Bush"), "shepherds bush");
    assert_eq!(
        normalise("London Liverpool Street Rail Station"),
        normalise("London Liverpool Street")
    );
}

#[test]
fn resolves_rail_names_on_their_line() {
    let network = network();
    let names = NameIndex::new(&network);
    let resolve = |name: &str, line: Line| names.resolve(name, line).map(|id| id.to_string());
    // Same name, a station per mode: each line finds its own.
    assert_eq!(
        resolve("Shepherds Bush Rail Station", Line::Mildmay).as_deref(),
        Some("910GSHPDSB")
    );
    assert_eq!(
        resolve("Shepherd's Bush", Line::Central).as_deref(),
        Some("940GZZLUSBC")
    );
    assert_eq!(
        resolve("Stratford (London) Rail Station", Line::Elizabeth).as_deref(),
        Some("910GSTFD")
    );
    assert_eq!(
        resolve("Queens Park (London) Rail Station", Line::Lioness).as_deref(),
        Some("940GZZLUQPS")
    );
    assert_eq!(
        resolve("New Cross ELL Rail Station", Line::Windrush).as_deref(),
        Some("9100NWCRELL1")
    );
}

#[test]
fn resolves_per_line() {
    let network = network();
    let names = NameIndex::new(&network);
    let district = names
        .resolve("Hammersmith", Line::District)
        .expect("District Hammersmith");
    let hc = names
        .resolve("Hammersmith", Line::HammersmithCity)
        .expect("H&C Hammersmith");
    assert_ne!(district, hc);
    let station = network.station(&hc).expect("known station");
    assert!(station.lines.contains(&Line::HammersmithCity));
}

#[test]
fn resolves_exact_names() {
    let network = network();
    let names = NameIndex::new(&network);
    let oxford = names
        .resolve("Oxford Circus", Line::Victoria)
        .expect("Oxford Circus");
    assert_eq!(oxford.as_str(), "940GZZLUOXC");
    assert!(names.resolve("Nowhere", Line::Victoria).is_none());
}

#[test]
fn drops_platforms_after_any_verb() {
    // Real sub-surface text, from the arrivals fixtures.
    assert_eq!(
        parse_location("Approaching Kings Cross St. Pancras Platform 1"),
        Location::Approaching(text("Kings Cross St. Pancras"))
    );
    assert_eq!(
        parse_location("Left Bow Road Platform 1"),
        Location::Left(text("Bow Road"))
    );
}
