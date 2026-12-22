//! OpenStreetMap's routes for our lines: parsing the OSM API's answers and the trimmed snapshot we
//! commit.
//!
//! OSM maps every service pattern as a route relation. A Tube one is `route=subway`, tagged
//! `network=London Underground` and `ref=<line name>`; a DLR one is `route=light_rail`, tagged
//! `network=Docklands Light Railway` with a service code for `ref` ("B-L"); an Elizabeth line or
//! Overground one is `route=train` with `ref` the bare line name ("Elizabeth", "Mildmay"). Its
//! `network` tag is no use for the Overground: most of them say `National Rail`, a few
//! `London Overground`. See [`line_from_tags`]. A relation's members are the track (ways with an empty role) and the stops
//! (nodes whose role starts with `stop`), both in running order. Only those, plus each relation's
//! id, version, line and name, go into the snapshot `data/osm/routes.json`, so builds are
//! repeatable and need no network. OSM data is © OpenStreetMap contributors, under the ODbL.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geo::pair;
use crate::{DataError, LatLon, Line, Mode};

/// The box (south, west, north, east) the rail routes are searched in: Reading to Shenfield.
/// Overpass keeps a relation with any member inside it; it guards against a line name reused as
/// a `ref` elsewhere in the world.
const RAIL_BBOX: (f64, f64, f64, f64) = (51.2, -1.1, 51.9, 0.5);

/// Words in a relation's name that mark it as a siding or depot move rather than a passenger
/// service. Their track leaves the running lines, so curves cut from them would be wrong.
const NON_SERVICE_WORDS: [&str; 3] = ["siding", "depot", "between switches"];

/// A stop on an OSM route: a platform or stop position, in running order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmStop {
    /// The stop's `name` tag; empty if it has none.
    pub name: String,
    /// Where it is.
    #[serde(with = "pair")]
    pub pos: LatLon,
}

/// One OSM route relation: a service pattern of one line in one direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsmRoute {
    /// The relation's OSM id.
    pub id: u64,
    /// The relation's OSM version, to tell when it was edited.
    pub version: u64,
    /// The line, from the relation's tags ([`line_from_tags`]).
    pub line: Line,
    /// The relation's name, such as `"Victoria line: Brixton → Walthamstow Central"`.
    pub name: String,
    /// Ids of its track ways, in member order.
    pub ways: Vec<u64>,
    /// Its stops, in member order.
    pub stops: Vec<OsmStop>,
}

impl OsmRoute {
    /// Returns `false` for sidings and depot moves, whose track leaves the running lines.
    #[must_use]
    pub fn is_service(&self) -> bool {
        let name = self.name.to_lowercase();
        !NON_SERVICE_WORDS.iter().any(|word| name.contains(word))
    }
}

/// One track way: its OSM id and coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct OsmWay {
    /// The way's OSM id.
    pub id: u64,
    /// Its points in order.
    pub points: Vec<LatLon>,
}

/// Every route relation of our lines plus the coordinates of their track ways, each way stored
/// once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OsmSnapshot {
    routes: Vec<OsmRoute>,
    ways: BTreeMap<u64, Vec<LatLon>>,
}

/// The snapshot's on-disk form: way coordinates as `[lat, lon]` pairs to keep the file small.
#[derive(Serialize, Deserialize)]
struct SnapshotFile {
    routes: Vec<OsmRoute>,
    ways: BTreeMap<u64, Vec<[f64; 2]>>,
}

impl OsmSnapshot {
    /// Adds a route and its ways, replacing any route with the same id. Ways shared with other
    /// routes are stored once.
    pub fn insert(&mut self, route: OsmRoute, ways: impl IntoIterator<Item = OsmWay>) {
        self.ways
            .extend(ways.into_iter().map(|way| (way.id, way.points)));
        self.routes.retain(|r| r.id != route.id);
        self.routes.push(route);
        self.routes.sort_by_key(|r| (r.line, r.id));
    }

    /// Returns every route, sorted by line then id.
    #[must_use]
    pub fn routes(&self) -> &[OsmRoute] {
        &self.routes
    }

    /// Returns the routes of `line`.
    pub fn routes_of(&self, line: Line) -> impl Iterator<Item = &OsmRoute> {
        self.routes.iter().filter(move |r| r.line == line)
    }

    /// Returns a way's coordinates, or `None` if the snapshot doesn't hold it.
    #[must_use]
    pub fn way(&self, id: u64) -> Option<&[LatLon]> {
        self.ways.get(&id).map(Vec::as_slice)
    }

    /// Returns the coordinates of a route's track ways in member order, skipping missing ones.
    #[must_use]
    pub fn track_of(&self, route: &OsmRoute) -> Vec<&[LatLon]> {
        route.ways.iter().filter_map(|&id| self.way(id)).collect()
    }

    /// Loads a snapshot saved with [`OsmSnapshot::save`].
    ///
    /// # Errors
    ///
    /// Returns a [`DataError`] if the file can't be read or isn't a snapshot.
    pub fn load(path: &Path) -> Result<Self, DataError> {
        let what = || path.display().to_string();
        let json = std::fs::read_to_string(path).map_err(|e| DataError::io(what(), e))?;
        let file: SnapshotFile =
            serde_json::from_str(&json).map_err(|e| DataError::json(what(), e))?;
        Ok(Self {
            routes: file.routes,
            ways: file
                .ways
                .into_iter()
                .map(|(id, points)| (id, points.into_iter().map(pair::from).collect()))
                .collect(),
        })
    }

    /// Saves the snapshot as JSON with one route or way per line, so a refresh diffs well in git.
    ///
    /// # Errors
    ///
    /// Returns a [`DataError`] if the file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), DataError> {
        let what = || path.display().to_string();
        let json_err = |e| DataError::json(what(), e);
        let mut out = String::from("{\n\"routes\": [\n");
        for (i, route) in self.routes.iter().enumerate() {
            out += &serde_json::to_string(route).map_err(json_err)?;
            out += if i + 1 < self.routes.len() {
                ",\n"
            } else {
                "\n"
            };
        }
        out += "],\n\"ways\": {\n";
        for (i, (id, points)) in self.ways.iter().enumerate() {
            let pairs: Vec<[f64; 2]> = points.iter().copied().map(pair::to).collect();
            let pairs = serde_json::to_string(&pairs).map_err(json_err)?;
            // Writing to a String can't fail.
            let _ = write!(out, "\"{id}\": {pairs}");
            out += if i + 1 < self.ways.len() { ",\n" } else { "\n" };
        }
        out += "}\n}\n";
        std::fs::write(path, out).map_err(|e| DataError::io(what(), e))
    }
}

/// Returns the Overpass query listing the route relations of every line in [`Line::ALL`].
///
/// Tags only, no geometry: every relation of a mode with an [`Mode::osm_network`] (the Tube's
/// `route=subway` and the DLR's `route=light_rail` relations), plus the `route=train` relations
/// whose `ref` is a rail line's [`Line::osm_ref`], inside London's wider box.
#[must_use]
pub fn routes_query() -> String {
    let by_network: String = Mode::ALL
        .into_iter()
        .filter_map(|mode| {
            let network = mode.osm_network()?;
            Some(format!(
                "relation[\"route\"=\"{}\"][\"network\"=\"{network}\"];",
                mode.osm_route()
            ))
        })
        .collect();
    let rail: Vec<&str> = Line::ALL
        .into_iter()
        .filter(|line| line.mode().osm_network().is_none())
        .filter_map(Line::osm_ref)
        .collect();
    let (south, west, north, east) = RAIL_BBOX;
    format!(
        "[out:json][timeout:90];({by_network}\
         relation[\"route\"=\"{train}\"][\"ref\"~\"^({refs})$\"]({south},{west},{north},{east});\
         );out tags;",
        train = Mode::Overground.osm_route(),
        refs = rail.join("|"),
    )
}

/// Finds the line an OSM route relation belongs to from its tags, or `None` if it isn't one of
/// ours.
///
/// The `route` tag must be the line's mode's ([`Mode::osm_route`]) and `ref` the line's
/// [`Line::osm_ref`]. A line with no `ref` of its own (the DLR) is found by its mode's
/// [`Mode::osm_network`] instead. Otherwise the `network` tag isn't checked: [`routes_query`]
/// already asks for the Tube's, and the rail routes' varies.
#[must_use]
pub fn line_from_tags<S: BuildHasher>(tags: &HashMap<String, String, S>) -> Option<Line> {
    let tag = |key: &str| tags.get(key).map(String::as_str);
    let route = tag("route")?;
    Line::ALL.into_iter().find(|line| {
        line.mode().osm_route() == route
            && match line.osm_ref() {
                Some(reference) => tag("ref") == Some(reference),
                None => tag("network").is_some() && tag("network") == line.mode().osm_network(),
            }
    })
}

/// Parses the ids of our lines' route relations from an Overpass answer (`out ids` or
/// `out tags`), keeping only those [`line_from_tags`] knows when tags are present. Sorted and
/// deduplicated.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't an Overpass JSON answer.
pub fn parse_route_ids(json: &str) -> Result<Vec<u64>, DataError> {
    #[derive(Deserialize)]
    struct Answer {
        elements: Vec<Element>,
    }
    #[derive(Deserialize)]
    struct Element {
        #[serde(rename = "type")]
        kind: String,
        id: u64,
        #[serde(default)]
        tags: Option<HashMap<String, String>>,
    }
    let answer: Answer =
        serde_json::from_str(json).map_err(|e| DataError::json("an Overpass answer", e))?;
    let mut ids: Vec<u64> = answer
        .elements
        .into_iter()
        .filter(|e| e.kind == "relation")
        .filter(|e| {
            e.tags
                .as_ref()
                .is_none_or(|tags| line_from_tags(tags).is_some())
        })
        .map(|e| e.id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Parses the OSM API's `relation/{id}/full.json` answer into the route and its track ways.
///
/// Returns `Ok(None)` if relation `id` isn't a route of one of our lines (no such relation, or
/// tags [`line_from_tags`] doesn't know).
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't an OSM API JSON answer.
pub fn parse_full_relation(
    json: &str,
    id: u64,
) -> Result<Option<(OsmRoute, Vec<OsmWay>)>, DataError> {
    let answer: ApiAnswer =
        serde_json::from_str(json).map_err(|e| DataError::json("an OSM API answer", e))?;
    let mut nodes = HashMap::new();
    let mut ways = HashMap::new();
    let mut relation = None;
    for element in answer.elements {
        match element {
            ApiElement::Node { id, lat, lon, tags } => {
                let name = tags.get("name").cloned().unwrap_or_default();
                nodes.insert(id, (LatLon { lat, lon }, name));
            }
            ApiElement::Way { id, nodes } => {
                ways.insert(id, nodes);
            }
            ApiElement::Relation {
                id: rel_id,
                version,
                tags,
                members,
            } if rel_id == id => relation = Some((version, tags, members)),
            ApiElement::Relation { .. } => {}
        }
    }

    let Some((version, tags, members)) = relation else {
        return Ok(None);
    };
    let Some(line) = line_from_tags(&tags) else {
        return Ok(None);
    };

    let mut route = OsmRoute {
        id,
        version,
        line,
        name: tags.get("name").cloned().unwrap_or_default(),
        ways: Vec::new(),
        stops: Vec::new(),
    };
    let mut track = Vec::new();
    for member in members {
        match (member.kind.as_str(), member.role.as_str()) {
            ("way", "") => {
                let Some(node_ids) = ways.get(&member.id) else {
                    continue;
                };
                let points: Vec<LatLon> = node_ids
                    .iter()
                    .filter_map(|n| nodes.get(n).map(|(pos, _)| *pos))
                    .collect();
                if points.len() >= 2 {
                    route.ways.push(member.id);
                    track.push(OsmWay {
                        id: member.id,
                        points,
                    });
                }
            }
            ("node", role) if role.starts_with("stop") => {
                if let Some((pos, name)) = nodes.get(&member.id) {
                    route.stops.push(OsmStop {
                        name: name.clone(),
                        pos: *pos,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(Some((route, track)))
}

/// The OSM API's answer: the relation, its member ways and every node they use.
#[derive(Deserialize)]
struct ApiAnswer {
    elements: Vec<ApiElement>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ApiElement {
    Node {
        id: u64,
        lat: f64,
        lon: f64,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Way {
        id: u64,
        nodes: Vec<u64>,
    },
    Relation {
        id: u64,
        #[serde(default)]
        version: u64,
        #[serde(default)]
        tags: HashMap<String, String>,
        members: Vec<ApiMember>,
    },
}

#[derive(Deserialize)]
struct ApiMember {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "ref")]
    id: u64,
    role: String,
}
