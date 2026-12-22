//! Matches the station names in TfL's free text to stations in the [`Network`].

use std::collections::HashMap;

use crate::{Line, Network, StationId};

/// Shortest name we'll match by prefix. TfL truncates some names ("Kings Cross St. P"); a short
/// prefix like "St" would match too many stations to be useful.
const MIN_PREFIX_LEN: usize = 8;

/// Names TfL's location text uses that don't match a station's name, even after
/// [`normalise`]. Left: the text's form; right: the station's normalised name.
///
/// Grown from the `fixture_names_all_resolve` test: add an entry when real TfL text fails to match.
const ALIASES: &[(&str, &str)] = &[
    // The Windrush's destination name for New Cross; ELL is the old East London Line.
    ("new cross ell", "new cross"),
    // The Central line's junction by Woodford, where the Hainault loop joins: "Between Woodford
    // Junction and Woodford". Read as Woodford, a train there is placed by time on the stretch
    // into its next stop.
    ("woodford junction", "woodford"),
];

/// Suffixes TfL puts on station names, in lower case, dropped by [`normalise`].
const NAME_SUFFIXES: [&str; 3] = [" underground station", " dlr station", " rail station"];

/// Reduces a station name to a matching key: lower case, no " Underground Station",
/// " DLR Station" or " Rail Station" suffix, "&" spelled "and", punctuation dropped and spaces collapsed.
///
/// `"King's Cross St. Pancras Underground Station"` → `"kings cross st pancras"`,
/// `"Shepherds Bush Rail Station"` → `"shepherds bush"`,
/// `"Stratford DLR Station"` → `"stratford"`.
#[must_use]
pub fn normalise(name: &str) -> String {
    let lower = name.to_lowercase();
    let lower = NAME_SUFFIXES
        .iter()
        .find_map(|suffix| lower.strip_suffix(suffix))
        .unwrap_or(&lower);
    let spelled = lower.replace('&', " and ");
    let cleaned: String = spelled
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Bracketed qualifiers that only name a line, besides any ending in " Line" (M8 rule 3).
const LINE_QUALIFIERS: &[&str] = &[
    "Line",
    "Bakerloo",
    "Central",
    "Circle",
    "District",
    "Jubilee",
    "Northern",
    "Piccadilly",
    "Victoria",
    "Metropolitan",
    "H&C",
    "Dist&Picc",
];

/// Bracketed qualifiers that only say the station is in London: "Stratford (London)".
const LONDON_QUALIFIER: &str = "London";

/// Stations TfL calls "London X" that the map calls "X", as Londoners do: the main-line termini
/// on the map. "London Bridge" and "London Fields" keep their names.
const LONDON_TERMINI: &[&str] = &["Euston", "Liverpool Street", "Paddington"];

/// TfL names the map spells another way. Left: TfL's name after the rules above; right: the
/// map's.
const DISPLAY_ALIASES: &[(&str, &str)] = &[
    // The Mildmay's station, without the apostrophe the Central line's has.
    ("Shepherds Bush", "Shepherd's Bush"),
    // The Windrush's destination name for New Cross: ELL is the old East London Line.
    ("New Cross ELL", "New Cross"),
];

/// Returns the name drawn on the map for a station's TfL name (M8 rule 3, M12).
///
/// - Drops a trailing `-Underground` and a bracketed qualifier that only names a line or says
///   "London": `"Paddington (H&C Line)-Underground"` → `"Paddington"`, `"Stratford (London)"` →
///   `"Stratford"`. A real qualifier stays: `"Kensington (Olympia)"`, `"Burnham (Berks)"`.
/// - Drops the "London " of a main-line terminus: `"London Euston"` → `"Euston"`, while
///   `"London Bridge"` stays.
/// - Spells a few names as the map does: `"Shepherds Bush"` → `"Shepherd's Bush"`.
///
/// Unlike [`NameIndex`]'s matching, this keeps case and punctuation.
#[must_use]
pub fn display_name(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_suffix("-Underground").unwrap_or(name);
    let name = without_dropped_qualifier(name).trim();
    let name = name
        .strip_prefix("London ")
        .filter(|rest| LONDON_TERMINI.contains(rest))
        .unwrap_or(name);
    DISPLAY_ALIASES
        .iter()
        .find(|(tfl, _)| *tfl == name)
        .map_or(name, |(_, map)| map)
        .to_owned()
}

/// Drops a bracketed qualifier that only names a line or says "London"; keeps any other.
fn without_dropped_qualifier(name: &str) -> &str {
    if let Some(i) = name.find(" (")
        && let Some(qualifier) = name.strip_suffix(')').and_then(|n| n.get(i + 2..))
        && (qualifier.ends_with(" Line")
            || LINE_QUALIFIERS.contains(&qualifier)
            || qualifier == LONDON_QUALIFIER)
    {
        return &name[..i];
    }
    name
}

/// Texts TfL's `towards` field holds when it doesn't know where a train is going, or the train
/// isn't in service. Compared ignoring case.
const NOT_DESTINATIONS: &[&str] = &["Check Front of Train", "Out Of Service", "Circle Line"];

/// Returns the destination to show for a train ([`crate::Train::destination`]), as a
/// [`display_name`].
///
/// `None` if the text is blank or one of TfL's placeholders, such as `"Check Front of Train"`,
/// which name no place.
#[must_use]
pub fn display_destination(destination: &str) -> Option<String> {
    let name = destination.trim();
    let known = !name.is_empty()
        && !NOT_DESTINATIONS
            .iter()
            .any(|text| text.eq_ignore_ascii_case(name));
    known.then(|| display_name(name))
}

/// Removes a bracketed qualifier: "Hammersmith (H&C Line)" → "Hammersmith".
fn without_qualifier(name: &str) -> &str {
    name.find(" (").map_or(name, |i| &name[..i])
}

/// Looks up stations by the names TfL's location text uses.
#[derive(Debug, Clone)]
pub struct NameIndex {
    by_key: HashMap<String, Vec<(StationId, Vec<Line>)>>,
}

impl NameIndex {
    /// Indexes every station under its normalised name, and also under that name without any
    /// bracketed qualifier, so "Hammersmith" finds both Hammersmith stations.
    #[must_use]
    pub fn new(network: &Network) -> Self {
        let mut by_key: HashMap<String, Vec<(StationId, Vec<Line>)>> = HashMap::new();
        for station in network.stations() {
            let entry = (station.id.clone(), station.lines.clone());
            let full = normalise(&station.name);
            let short = normalise(without_qualifier(&station.name));
            by_key.entry(full.clone()).or_default().push(entry.clone());
            if short != full {
                by_key.entry(short).or_default().push(entry);
            }
        }
        Self { by_key }
    }

    /// Finds the station called `name` that `line` serves.
    ///
    /// Tries, in order: the exact normalised name, a known alias, the name without a bracketed
    /// qualifier, and a unique station whose name starts with it (TfL truncates long names).
    /// When several stations share a name, picks the one on `line`.
    #[must_use]
    pub fn resolve(&self, name: &str, line: Line) -> Option<StationId> {
        let key = normalise(name);
        let alias = ALIASES
            .iter()
            .find(|(from, _)| *from == key)
            .map(|(_, to)| (*to).to_owned());
        let short = normalise(without_qualifier(name));
        [Some(key.clone()), alias, Some(short)]
            .into_iter()
            .flatten()
            .find_map(|k| self.by_key.get(&k).and_then(|c| pick(c, line)))
            .or_else(|| self.by_prefix(&key, line))
    }

    fn by_prefix(&self, key: &str, line: Line) -> Option<StationId> {
        if key.len() < MIN_PREFIX_LEN {
            return None;
        }
        let mut found: Vec<&(StationId, Vec<Line>)> = self
            .by_key
            .iter()
            .filter(|(k, _)| k.starts_with(key))
            .flat_map(|(_, candidates)| candidates)
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found.dedup_by(|a, b| a.0 == b.0);
        let owned: Vec<(StationId, Vec<Line>)> = found.into_iter().cloned().collect();
        pick(&owned, line)
    }
}

/// Picks the candidate on `line`; otherwise the only candidate if just one shares the name, or
/// the only one of `line`'s mode (a Tube train's text near Liverpool Street means the Tube
/// station, not the Elizabeth line's of the same name).
fn pick(candidates: &[(StationId, Vec<Line>)], line: Line) -> Option<StationId> {
    let same_mode = |lines: &[Line]| lines.iter().any(|l| l.mode() == line.mode());
    candidates
        .iter()
        .find(|(_, lines)| lines.contains(&line))
        .or_else(|| only(candidates.iter()))
        .or_else(|| only(candidates.iter().filter(|(_, lines)| same_mode(lines))))
        .map(|(id, _)| id.clone())
}

/// Returns the one item, or `None` if there are none or several.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::{display_destination, display_name, normalise};

    #[test]
    fn every_mode_suffix_is_dropped() {
        assert_eq!(normalise("Stratford DLR Station"), "stratford");
        assert_eq!(normalise("Stratford Underground Station"), "stratford");
        assert_eq!(
            normalise("Stratford (London) Rail Station"),
            "stratford london"
        );
        assert_eq!(
            normalise("Custom House (for ExCel) DLR Station"),
            "custom house for excel"
        );
        // Only as a suffix.
        assert_eq!(normalise("DLR Station Road"), "dlr station road");
    }

    #[test]
    fn dlr_display_names_keep_their_qualifiers() {
        for name in [
            "Cutty Sark (for Maritime Greenwich)",
            "Custom House (for ExCel)",
            "King George V",
            "London City Airport",
        ] {
            assert_eq!(display_name(name), name);
        }
    }

    #[test]
    fn placeholder_destinations_are_dropped() {
        for text in [
            "Check Front of Train",
            "CHECK FRONT OF TRAIN",
            "Out Of Service",
            "Circle Line",
            " ",
            "",
        ] {
            assert_eq!(display_destination(text), None, "{text:?}");
        }
        assert_eq!(display_destination("Brixton").as_deref(), Some("Brixton"));
        assert_eq!(
            display_destination("Hammersmith (H&C Line)").as_deref(),
            Some("Hammersmith")
        );
    }

    #[test]
    fn display_names() {
        // M8 rule 3: the six names that change on today's data, and a real qualifier that stays.
        let cases = [
            ("Edgware Road (Bakerloo)", "Edgware Road"),
            ("Edgware Road (Circle Line)", "Edgware Road"),
            ("Hammersmith (H&C Line)", "Hammersmith"),
            ("Hammersmith (Dist&Picc Line)", "Hammersmith"),
            ("Paddington (H&C Line)-Underground", "Paddington"),
            ("Shepherd's Bush (Central)", "Shepherd's Bush"),
            ("Kensington (Olympia)", "Kensington (Olympia)"),
            ("King's Cross St. Pancras", "King's Cross St. Pancras"),
            ("Bank", "Bank"),
        ];
        for (tfl, want) in cases {
            assert_eq!(display_name(tfl), want, "{tfl}");
        }
    }

    #[test]
    fn rail_display_names() {
        // M12: the Elizabeth line's and the Overground's names, as everyday names.
        let cases = [
            ("Stratford (London)", "Stratford"),
            ("Richmond (London)", "Richmond"),
            ("Cambridge Heath (London)", "Cambridge Heath"),
            ("London Paddington", "Paddington"),
            ("London Liverpool Street", "Liverpool Street"),
            ("London Euston", "Euston"),
            ("Shepherds Bush", "Shepherd's Bush"),
            ("New Cross ELL", "New Cross"),
            // Real names and qualifiers stay.
            ("London Bridge", "London Bridge"),
            ("London Fields", "London Fields"),
            ("Burnham (Berks)", "Burnham (Berks)"),
            ("Langley (Berks)", "Langley (Berks)"),
            ("Kensington (Olympia)", "Kensington (Olympia)"),
            ("Custom House (for ExCel)", "Custom House (for ExCel)"),
            ("Walthamstow Queens Road", "Walthamstow Queens Road"),
        ];
        for (tfl, want) in cases {
            assert_eq!(display_name(tfl), want, "{tfl}");
        }
    }
}
