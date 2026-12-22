//! The network: stations and the edges between adjacent stations on each line.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geo::pair;
use crate::{DataError, LatLon, Line, RouteSequence, StopPoint};

/// Suffixes TfL puts on station names, dropped to get the everyday name.
const STATION_SUFFIXES: [&str; 3] = [" Underground Station", " DLR Station", " Rail Station"];

/// Station names whose " Station" isn't part of the name, where TfL left out the usual suffix
/// (the Windrush's `9100NWCRELL1`). A bare " Station" can't be dropped everywhere: think of
/// Battersea Power Station.
const BARE_STATION_NAMES: [&str; 1] = ["New Cross Station"];

/// Prefix of the `topMostParentId` of a station inside an interchange complex, such as
/// `HUBPAD` (Paddington's Tube, Elizabeth line and main-line stations).
const HUB_PREFIX: &str = "HUB";

/// Ids that name the same platforms as another id, so the build keeps one station for both.
/// Left: the id dropped; right: the id kept.
///
/// Every other station keeps its own id, even inside one interchange (Paddington's Tube,
/// Elizabeth line and main-line stations are apart). These are the exceptions:
///
/// - The Mildmay's route sequences end at `910GCLPHMJC` one way and start at `910GCLPHMJ1` the
///   other, 5 m apart; the Windrush uses `910GCLPHMJ1`.
/// - Where an Overground line runs on the same track as a Tube line
///   ([`Line::shares_track_with`]), the two stop at the same platforms under a Tube id and a
///   rail id 3–46 m apart: the Lioness and the Bakerloo from Queen's Park to Harrow &
///   Wealdstone, the Mildmay and the District from Gunnersbury to Richmond. One station each
///   lets the two lines be drawn side by side between them, as on the TfL map; two would draw one
///   line over the other.
const SAME_STATION: [(&str, &str); 14] = [
    ("910GCLPHMJC", "910GCLPHMJ1"),
    ("910GQPRK", "940GZZLUQPS"),
    ("910GKENSLG", "940GZZLUKSL"),
    ("910GWLSDJHL", "940GZZLUWJN"),
    ("910GHARLSDN", "940GZZLUHSN"),
    ("910GSTNBGPK", "940GZZLUSGP"),
    ("910GWMBY", "940GZZLUWYC"),
    ("910GNWEMBLY", "940GZZLUNWY"),
    ("910GSKENTON", "940GZZLUSKT"),
    ("910GKTON", "940GZZLUKEN"),
    ("910GHROW", "940GZZLUHAW"),
    ("910GGNRSBRY", "940GZZLUGBY"),
    ("910GKEWGRDN", "940GZZLUKWG"),
    ("910GRICHMND", "940GZZLURMD"),
];

/// Ids TfL's arrivals use for a station that a line's route sequences call by another id in the
/// same complex. Left: the arrivals' id; right: the route's. Used only when the line doesn't stop
/// at the left id itself: the Windrush does stop at `910GWCHAPEL`, the Elizabeth line at
/// `910GWCHAPXR`.
///
/// Checked against live arrivals and route sequences (2026-12-22): Elizabeth line predictions at
/// Whitechapel, Farringdon and Abbey Wood, and Windrush destinations at New Cross.
const STATION_ALIASES: [(&str, &str); 4] = [
    ("910GWCHAPEL", "910GWCHAPXR"),
    ("910GFRNDNLT", "910GFRNDXR"),
    ("910GABWD", "910GABWDXR"),
    ("910GNWCRELL", "9100NWCRELL1"),
];

/// Main-line termini where TfL's arrivals list each Elizabeth line core train a second time,
/// under the terminus id, at platform A or B: the same prediction, same ETA, as at the core
/// station's own id. Left: the terminus id; right: the core station's. The network keeps them
/// apart (the termini's only Elizabeth line neighbours are Acton Main Line and Stratford), so
/// these predictions must be read as the core station's ([`Network::core_platform`]).
///
/// Checked against live arrivals (2026-12-22): every Elizabeth line prediction at
/// `910GPADTON` and `910GLIVST` was at platform A or B and had a twin at the core id.
const CORE_PLATFORMS: [(&str, &str); 2] =
    [("910GPADTON", "910GPADTLL"), ("910GLIVST", "910GLIVSTLL")];

/// The Elizabeth line's core platforms at the termini in [`CORE_PLATFORMS`].
const CORE_PLATFORM_NAMES: [&str; 2] = ["A", "B"];

/// A station's NaPTAN id, such as `940GZZLUOXC` (Oxford Circus), `940GZZDLSTD` (Stratford's DLR
/// platforms) or `910GSTFD` (Stratford's Elizabeth line and Overground platforms).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StationId(String);

impl StationId {
    /// Wraps a NaPTAN id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A station and the lines that serve it.
///
/// Each mode keeps its own station, even inside one interchange: Paddington is four stations
/// (two Tube, the Elizabeth line's and the main line's), joined by their [`Station::hub`]. Only
/// stations whose platforms two modes share are one ([`Network::same_station`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Station {
    /// The station's NaPTAN id.
    pub id: StationId,
    /// Everyday name, such as `"Oxford Circus"`: TfL's name without its " Underground Station",
    /// " DLR Station" or " Rail Station" suffix.
    pub name: String,
    /// Where the station is.
    pub pos: LatLon,
    /// Lines that stop here, sorted.
    pub lines: Vec<Line>,
    /// The interchange complex the station belongs to, such as `"HUBPAD"`, from TfL's
    /// `topMostParentId`; `None` for a station that isn't part of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
}

/// A stretch of one line between two adjacent stations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    /// The line this stretch belongs to.
    pub line: Line,
    /// One end.
    pub a: StationId,
    /// The other end.
    pub b: StationId,
    /// The track from `a` to `b`: the real curve from OpenStreetMap where one was found,
    /// otherwise the straight segment between the stations.
    #[serde(with = "pair::list")]
    pub path: Vec<LatLon>,
}

/// The on-disk form of a [`Network`]: JSON object keys must be strings, so it stores plain lists.
#[derive(Deserialize)]
struct NetworkFile {
    stations: Vec<Station>,
    edges: Vec<Edge>,
}

/// Lookup tables rebuilt from the lists whenever a network is created or loaded.
#[derive(Debug, Clone, Default)]
struct Index {
    station: HashMap<StationId, usize>,
    neighbours: HashMap<(Line, StationId), Vec<StationId>>,
    edge: HashMap<(Line, StationId, StationId), usize>,
}

/// Stations plus the edges joining adjacent stations on each line.
#[derive(Debug, Clone)]
pub struct Network {
    stations: Vec<Station>,
    edges: Vec<Edge>,
    index: Index,
}

impl Network {
    /// Builds the network from TfL route sequences.
    ///
    /// Stations and coordinates come from `stopPointSequences` (never the hub-based `stations`
    /// list), one station per NaPTAN id except the few ids that name the same platforms
    /// ([`Network::same_station`]). Each pair of consecutive stops becomes an edge, and the last
    /// stop of a sequence is joined to the first stop of every sequence listed in its
    /// `nextBranchIds`. Each pair of stations appears once per line, whichever direction it was
    /// seen in.
    #[must_use]
    pub fn from_routes(routes: &[(Line, RouteSequence)]) -> Self {
        let mut builder = Builder::default();
        for (line, route) in routes {
            let by_branch: HashMap<u32, &[StopPoint]> = route
                .stop_point_sequences
                .iter()
                .map(|seq| (seq.branch_id, seq.stop_point.as_slice()))
                .collect();
            // Every station first: a branch's edges reach the first stop of later sequences.
            for stop in route
                .stop_point_sequences
                .iter()
                .flat_map(|s| &s.stop_point)
            {
                builder.add_station(*line, stop);
            }
            for seq in &route.stop_point_sequences {
                for pair in seq.stop_point.windows(2) {
                    builder.add_edge(*line, &pair[0], &pair[1]);
                }
                let Some(last) = seq.stop_point.last() else {
                    continue;
                };
                for next in &seq.next_branch_ids {
                    if let Some(first) = by_branch.get(next).and_then(|stops| stops.first()) {
                        builder.add_edge(*line, last, first);
                    }
                }
            }
        }
        Self::indexed(builder.stations, builder.edges)
    }

    /// Loads a network saved with [`Network::save`].
    ///
    /// # Errors
    ///
    /// Returns a [`DataError`] if the file can't be read or isn't a saved network.
    pub fn load(path: &Path) -> Result<Self, DataError> {
        let what = || path.display().to_string();
        let json = std::fs::read_to_string(path).map_err(|e| DataError::io(what(), e))?;
        Self::parse_named(&json, what())
    }

    /// Parses a network from the JSON text [`Network::save`] writes, for example one embedded
    /// in the app with `include_str!`.
    ///
    /// # Errors
    ///
    /// Returns a [`DataError`] if the text isn't a saved network.
    pub fn parse(json: &str) -> Result<Self, DataError> {
        Self::parse_named(json, "network JSON")
    }

    fn parse_named(json: &str, what: impl Into<String>) -> Result<Self, DataError> {
        let file: NetworkFile = serde_json::from_str(json).map_err(|e| DataError::json(what, e))?;
        Ok(Self::indexed(file.stations, file.edges))
    }

    /// Returns the south-west and north-east corners of the box holding every station, or
    /// `None` for an empty network.
    #[must_use]
    pub fn bounds(&self) -> Option<(LatLon, LatLon)> {
        let first = self.stations.first()?.pos;
        let (mut sw, mut ne) = (first, first);
        for station in &self.stations {
            sw.lat = sw.lat.min(station.pos.lat);
            sw.lon = sw.lon.min(station.pos.lon);
            ne.lat = ne.lat.max(station.pos.lat);
            ne.lon = ne.lon.max(station.pos.lon);
        }
        Some((sw, ne))
    }

    /// Saves the network as JSON with one station or edge per line, so a rebuild diffs well in
    /// git: a changed curve shows up as its one edge's line.
    ///
    /// # Errors
    ///
    /// Returns a [`DataError`] if the file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), DataError> {
        let what = || path.display().to_string();
        let mut json = String::from("{\n\"stations\": [\n");
        json += &one_per_line(&self.stations).map_err(|e| DataError::json(what(), e))?;
        json += "],\n\"edges\": [\n";
        json += &one_per_line(&self.edges).map_err(|e| DataError::json(what(), e))?;
        json += "]\n}\n";
        std::fs::write(path, json).map_err(|e| DataError::io(what(), e))
    }

    /// Returns every station.
    #[must_use]
    pub fn stations(&self) -> &[Station] {
        &self.stations
    }

    /// Returns every edge.
    #[must_use]
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Finds a station by id.
    #[must_use]
    pub fn station(&self, id: &StationId) -> Option<&Station> {
        self.index.station.get(id).map(|&i| &self.stations[i])
    }

    /// Returns the id the build keeps for `id`: itself, unless it names the same platforms as
    /// another id (`910GCLPHMJC` → `910GCLPHMJ1`, the Lioness's `910GKTON` → the Bakerloo's
    /// `940GZZLUKEN` at Kenton).
    #[must_use]
    pub fn same_station(id: &str) -> &str {
        SAME_STATION
            .iter()
            .find(|(from, _)| *from == id)
            .map_or(id, |(_, to)| to)
    }

    /// Returns the alias TfL's arrivals use `id` for, if any: `910GWCHAPEL` → `910GWCHAPXR`.
    /// See [`Network::resolve`], which only follows it when the line needs it.
    #[must_use]
    pub fn station_alias(id: &str) -> Option<&'static str> {
        STATION_ALIASES
            .iter()
            .find(|(from, _)| *from == id)
            .map(|(_, to)| *to)
    }

    /// Returns the core station a prediction at main-line terminus `id` on `platform` really is
    /// for: `910GPADTON` platform A → `910GPADTLL` (Paddington's Elizabeth line core station).
    /// `None` for any other id or platform.
    #[must_use]
    pub fn core_platform(id: &str, platform: Option<&str>) -> Option<&'static str> {
        platform
            .filter(|name| CORE_PLATFORM_NAMES.contains(name))
            .and_then(|_| CORE_PLATFORMS.iter().find(|(from, _)| *from == id))
            .map(|(_, to)| *to)
    }

    /// Finds the station of `line` that an id from TfL's arrivals means: the id itself if `line`
    /// stops there, else the station it names the same platforms as ([`Network::same_station`]),
    /// else its alias ([`Network::station_alias`]) if `line` stops there. `None` if none of
    /// those is a station of `line`.
    ///
    /// For example, Elizabeth line predictions at `910GWCHAPEL` (the Overground's Whitechapel
    /// id) resolve to `910GWCHAPXR`, while Windrush predictions there stay at `910GWCHAPEL`.
    #[must_use]
    pub fn resolve(&self, line: Line, id: &str) -> Option<&Station> {
        let on_line = |id: &str| {
            self.station(&StationId::new(id))
                .filter(|s| s.lines.contains(&line))
        };
        on_line(id)
            .or_else(|| on_line(Self::same_station(id)))
            .or_else(|| Self::station_alias(id).and_then(on_line))
    }

    /// Returns the stations in the same interchange complex as `id` ([`Station::hub`]),
    /// including `id`'s own; just that station if it has no hub, and empty if there's no such
    /// station.
    #[must_use]
    pub fn hub_of(&self, id: &StationId) -> Vec<&Station> {
        let Some(station) = self.station(id) else {
            return Vec::new();
        };
        match &station.hub {
            Some(hub) => self
                .stations
                .iter()
                .filter(|s| s.hub.as_ref() == Some(hub))
                .collect(),
            None => vec![station],
        }
    }

    /// Returns every line that stops anywhere in `id`'s interchange complex
    /// ([`Network::hub_of`]), sorted: Tube Liverpool Street gives its own four lines plus the
    /// Elizabeth line and the Weaver. Empty if there's no such station.
    #[must_use]
    pub fn hub_lines(&self, id: &StationId) -> Vec<Line> {
        let mut lines: Vec<Line> = self
            .hub_of(id)
            .into_iter()
            .flat_map(|s| s.lines.iter().copied())
            .collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// Returns the stations of every interchange complex, by hub id, each list in network
    /// order. Stations with no hub are left out; a hub may hold a single station.
    #[must_use]
    pub fn hubs(&self) -> BTreeMap<&str, Vec<&Station>> {
        let mut hubs: BTreeMap<&str, Vec<&Station>> = BTreeMap::new();
        for station in &self.stations {
            if let Some(hub) = &station.hub {
                hubs.entry(hub.as_str()).or_default().push(station);
            }
        }
        hubs
    }

    /// Returns the stations next to `id` on `line`; empty if `line` doesn't stop there.
    #[must_use]
    pub fn neighbours(&self, line: Line, id: &StationId) -> &[StationId] {
        self.index
            .neighbours
            .get(&(line, id.clone()))
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the track of `line` from `a` to `b`, or `None` if they aren't adjacent on it.
    ///
    /// The path always runs from `a` to `b`, whichever way round the edge is stored.
    #[must_use]
    pub fn path(&self, line: Line, a: &StationId, b: &StationId) -> Option<Vec<LatLon>> {
        let (i, reversed) = self.find_edge(line, a, b)?;
        let path = &self.edges[i].path;
        Some(if reversed {
            path.iter().rev().copied().collect()
        } else {
            path.clone()
        })
    }

    /// Finds the edge of `line` joining `a` and `b`: its index in [`Network::edges`], and
    /// `true` if it's stored the other way round (from `b` to `a`).
    #[must_use]
    pub fn find_edge(&self, line: Line, a: &StationId, b: &StationId) -> Option<(usize, bool)> {
        if let Some(&i) = self.index.edge.get(&(line, a.clone(), b.clone())) {
            return Some((i, false));
        }
        self.index
            .edge
            .get(&(line, b.clone(), a.clone()))
            .map(|&i| (i, true))
    }

    /// Builds a network from its stations and edges, for example after replacing edge paths.
    #[must_use]
    pub fn new(stations: Vec<Station>, edges: Vec<Edge>) -> Self {
        Self::indexed(stations, edges)
    }

    fn indexed(stations: Vec<Station>, edges: Vec<Edge>) -> Self {
        let mut index = Index::default();
        for (i, station) in stations.iter().enumerate() {
            index.station.insert(station.id.clone(), i);
        }
        for (i, edge) in edges.iter().enumerate() {
            index
                .edge
                .insert((edge.line, edge.a.clone(), edge.b.clone()), i);
            for (from, to) in [(&edge.a, &edge.b), (&edge.b, &edge.a)] {
                index
                    .neighbours
                    .entry((edge.line, from.clone()))
                    .or_default()
                    .push(to.clone());
            }
        }
        Self {
            stations,
            edges,
            index,
        }
    }
}

/// Accumulates stations and deduplicated edges while reading route sequences.
#[derive(Default)]
struct Builder {
    stations: Vec<Station>,
    station_index: HashMap<String, usize>,
    edges: Vec<Edge>,
    seen_edges: HashSet<(Line, String, String)>,
}

impl Builder {
    fn add_station(&mut self, line: Line, stop: &StopPoint) {
        let id = Network::same_station(&stop.id);
        let i = *self.station_index.entry(id.to_owned()).or_insert_with(|| {
            self.stations.push(Station {
                id: StationId::new(id),
                name: everyday_name(&stop.name).to_owned(),
                pos: LatLon {
                    lat: stop.lat,
                    lon: stop.lon,
                },
                lines: Vec::new(),
                hub: stop
                    .top_most_parent_id
                    .as_deref()
                    .filter(|parent| parent.starts_with(HUB_PREFIX))
                    .map(str::to_owned),
            });
            self.stations.len() - 1
        });
        let lines = &mut self.stations[i].lines;
        if let Err(at) = lines.binary_search(&line) {
            lines.insert(at, line);
        }
    }

    fn add_edge(&mut self, line: Line, a: &StopPoint, b: &StopPoint) {
        let (a_id, b_id) = (Network::same_station(&a.id), Network::same_station(&b.id));
        if a_id == b_id {
            return;
        }
        let key = if a_id < b_id {
            (line, a_id.to_owned(), b_id.to_owned())
        } else {
            (line, b_id.to_owned(), a_id.to_owned())
        };
        if self.seen_edges.insert(key) {
            // The kept station's position, so the straight path ends on its dot.
            let pos = |id: &str| self.stations[self.station_index[id]].pos;
            self.edges.push(Edge {
                line,
                a: StationId::new(a_id),
                b: StationId::new(b_id),
                path: vec![pos(a_id), pos(b_id)],
            });
        }
    }
}

/// Serializes each item as compact JSON on its own line, separated by commas.
fn one_per_line<T: Serialize>(items: &[T]) -> Result<String, serde_json::Error> {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        out += &serde_json::to_string(item)?;
        out += if i + 1 < items.len() { ",\n" } else { "\n" };
    }
    Ok(out)
}

/// Drops TfL's " Underground Station", " DLR Station" or " Rail Station" suffix.
///
/// `"Oxford Circus Underground Station"` → `"Oxford Circus"`,
/// `"Canary Wharf DLR Station"` → `"Canary Wharf"`,
/// `"London Paddington Rail Station"` → `"London Paddington"`.
#[must_use]
pub fn everyday_name(name: &str) -> &str {
    if BARE_STATION_NAMES.contains(&name) {
        return name.strip_suffix(" Station").unwrap_or(name);
    }
    STATION_SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name)
}

/// Parses one of TfL's `lineStrings`: JSON text holding a list of `[lon, lat]` polylines.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't a list of coordinate lists.
pub fn parse_line_strings(text: &str) -> Result<Vec<Vec<LatLon>>, DataError> {
    let raw: Vec<Vec<[f64; 2]>> =
        serde_json::from_str(text).map_err(|e| DataError::json("a TfL lineString", e))?;
    Ok(raw
        .into_iter()
        .map(|polyline| {
            polyline
                .into_iter()
                .map(|[lon, lat]| LatLon { lat, lon })
                .collect()
        })
        .collect())
}
