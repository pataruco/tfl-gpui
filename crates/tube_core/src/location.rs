//! Reads TfL's free-text `currentLocation` ("Between Euston and Warren Street", "At Platform", …).

/// Where TfL says a train is, parsed from its `currentLocation` text.
///
/// Station names are kept as TfL wrote them; [`crate::NameIndex`] resolves them to stations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// "At Platform": at the station the prediction is for.
    AtPlatform,
    /// "At X" or "At X Platform N": standing at station X.
    At(String),
    /// "Between A and B": on the track from A towards B.
    Between(String, String),
    /// "Approaching X": about to arrive at X.
    Approaching(String),
    /// "Left X", "Departed X", "Leaving X" or "Departing X": just pulled out of X.
    Left(String),
    /// In sidings or a depot, out of service.
    Siding,
    /// Anything else: blank, "Kennington Loop", "North of Regents Park", …
    Unknown,
}

/// Verbs TfL uses for a train that has just pulled out of a station.
const LEFT_PREFIXES: [&str; 4] = ["Left ", "Departed ", "Leaving ", "Departing "];

/// Parses a `currentLocation` string. Never fails: text it doesn't recognise is
/// [`Location::Unknown`].
#[must_use]
pub fn parse_location(raw: &str) -> Location {
    let text = collapse_spaces(raw);
    if text.is_empty() {
        return Location::Unknown;
    }
    if text == "At Platform" {
        return Location::AtPlatform;
    }
    if text.contains("Siding") || text.contains("Depot") {
        return Location::Siding;
    }
    if let Some(rest) = text.strip_prefix("Between ")
        && let Some((a, b)) = rest.split_once(" and ")
    {
        return Location::Between(station_name(a), station_name(b));
    }
    if let Some(station) = text.strip_prefix("Approaching ") {
        return Location::Approaching(station_name(station));
    }
    for prefix in LEFT_PREFIXES {
        if let Some(station) = text.strip_prefix(prefix) {
            return Location::Left(station_name(station));
        }
    }
    if let Some(station) = text.strip_prefix("At ") {
        return Location::At(without_platform(station).to_owned());
    }
    if text.contains(" Platform ") {
        return Location::At(without_platform(&text).to_owned());
    }
    Location::Unknown
}

/// Rewrites a record's `currentLocation` into a key that every record of the same train shares:
/// "At Platform" (only on the record for the station the train is standing at) becomes
/// "At <that station>", and platform numbers are dropped.
pub(crate) fn normalise_location(raw: &str, station_name: &str) -> String {
    let text = collapse_spaces(raw);
    if text == "At Platform" {
        return format!("At {station_name}");
    }
    without_platform(&text).to_owned()
}

/// Drops a trailing " Platform N": "Oxford Circus Platform 3" → "Oxford Circus".
fn without_platform(text: &str) -> &str {
    text.find(" Platform ").map_or(text, |i| &text[..i])
}

/// Trims and turns runs of spaces into one; TfL's text sometimes has doubled or trailing spaces.
fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A station name from location text, without any platform: the sub-surface lines write
/// "Approaching Bow Road Platform 1".
fn station_name(text: &str) -> String {
    without_platform(text).to_owned()
}
