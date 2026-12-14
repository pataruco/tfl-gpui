//! The Underground network: stations and the edges between adjacent stations on each line.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geo::pair;
use crate::{DataError, LatLon, Line, RouteSequence, StopPoint};

/// Suffix TfL puts on every station name; dropped to get the everyday name.
const STATION_SUFFIX: &str = " Underground Station";

/// A station's NaPTAN id, such as `940GZZLUOXC` (Oxford Circus).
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Station {
    /// The station's NaPTAN id.
    pub id: StationId,
    /// Everyday name, such as `"Oxford Circus"`.
    pub name: String,
    /// Where the station is.
    pub pos: LatLon,
    /// Lines that stop here, sorted.
    pub lines: Vec<Line>,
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
    /// list). Each pair of consecutive stops becomes an edge, and the last stop of a sequence is
    /// joined to the first stop of every sequence listed in its `nextBranchIds`. Each pair of
    /// stations appears once per line, whichever direction it was seen in.
    #[must_use]
    pub fn from_routes(routes: &[(Line, RouteSequence)]) -> Self {
        let mut builder = Builder::default();
        for (line, route) in routes {
            let by_branch: HashMap<u32, &[StopPoint]> = route
                .stop_point_sequences
                .iter()
                .map(|seq| (seq.branch_id, seq.stop_point.as_slice()))
                .collect();
            for seq in &route.stop_point_sequences {
                for stop in &seq.stop_point {
                    builder.add_station(*line, stop);
                }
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
        let i = *self
            .station_index
            .entry(stop.id.clone())
            .or_insert_with(|| {
                self.stations.push(Station {
                    id: StationId::new(&stop.id),
                    name: everyday_name(&stop.name).to_owned(),
                    pos: LatLon {
                        lat: stop.lat,
                        lon: stop.lon,
                    },
                    lines: Vec::new(),
                });
                self.stations.len() - 1
            });
        let lines = &mut self.stations[i].lines;
        if let Err(at) = lines.binary_search(&line) {
            lines.insert(at, line);
        }
    }

    fn add_edge(&mut self, line: Line, a: &StopPoint, b: &StopPoint) {
        if a.id == b.id {
            return;
        }
        let key = if a.id < b.id {
            (line, a.id.clone(), b.id.clone())
        } else {
            (line, b.id.clone(), a.id.clone())
        };
        if self.seen_edges.insert(key) {
            self.edges.push(Edge {
                line,
                a: StationId::new(&a.id),
                b: StationId::new(&b.id),
                path: vec![
                    LatLon {
                        lat: a.lat,
                        lon: a.lon,
                    },
                    LatLon {
                        lat: b.lat,
                        lon: b.lon,
                    },
                ],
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

/// Drops TfL's " Underground Station" suffix: `"Oxford Circus Underground Station"` → `"Oxford Circus"`.
fn everyday_name(name: &str) -> &str {
    name.strip_suffix(STATION_SUFFIX).unwrap_or(name)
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
