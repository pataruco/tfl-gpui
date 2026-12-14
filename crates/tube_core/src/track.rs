//! Real track curves: cutting OpenStreetMap's track into station-to-station pieces.
//!
//! For each edge (line L between adjacent stations A and B) the matcher:
//!
//! 1. chains each OSM route's track ways into polylines ([`chain_ways`]);
//! 2. prefers routes that *serve* the edge, stopping at A and B one after the other;
//! 3. snaps A and B to every *pass* of the track within [`SNAP_MAX_M`], and keeps the pair of
//!    passes closest together along it — the Circle line passes Edgware Road twice;
//! 4. accepts a track end beyond [`SNAP_MAX_M`] when the route's own stop is there (Heathrow T5);
//! 5. ranks candidates by how close the stations snapped, among those that don't detour much
//!    more than the best;
//! 6. rejects a long detour that runs past another station of the line, and an edge so short
//!    that the snapping dominates it;
//! 7. bends the cut ends onto the station dots ([`warp_join`]), since TfL gives one point per
//!    station complex, which can sit a few hundred metres from a line's platforms.
//!
//! Anything that fails keeps the straight segment, and every decision is reported.
//! Distances are in metres in a flat projection around London: accurate enough across the map.

use std::collections::HashSet;

use crate::{Edge, LatLon, Line, Network, OsmRoute, OsmSnapshot, Station, StationId, WorldPx};

/// Metres per degree of latitude (and of longitude at the equator).
const METRES_PER_DEGREE: f64 = 111_320.0;

/// Latitude the flat projection is centred on; London spans about ±0.3° of it.
const LONDON_LATITUDE: f64 = 51.5;

/// Furthest a station may be from the track and still snap to it. 400 m snaps
/// West Kensington onto Earl's Court's track; real interchange offsets reach about 270 m.
pub const SNAP_MAX_M: f64 = 300.0;

/// Furthest an OSM stop may be from a station to count as that station.
pub const STOP_MATCH_M: f64 = 400.0;

/// Furthest an OSM stop may be from the end of a route's track for that end to stand in for the
/// stop's station, when the station itself is beyond [`SNAP_MAX_M`].
pub const TERMINUS_STOP_M: f64 = 50.0;

/// Curves longer than this many times the straight distance are checked for detours.
pub const DETOUR_RATIO: f64 = 1.6;

/// How much more a candidate may detour than the most direct one and still be chosen for
/// snapping closer.
pub const RATIO_SLACK: f64 = 0.2;

/// A detour that passes this close to another station of the line went the wrong way.
pub const DETOUR_STATION_M: f64 = 150.0;

/// A route that stops at a station must have that stop on the track it is cut from: within
/// this distance of the track…
pub const STOP_ON_TRACK_M: f64 = 60.0;

/// …and within this distance along it of where the station snaps (stop nodes sit anywhere on a
/// platform, which can be 150 m long). OSM routes with missing ways otherwise give cuts along
/// some other track nearby.
pub const STOP_REACH_M: f64 = 250.0;

/// An edge whose snapping is more than this share of the curve's length is too short to trust.
pub const MAX_SNAP_SHARE: f64 = 0.5;

/// Detail kept in stored curves: a quarter of a pixel at the deepest zoom, about 0.2 m.
const STORED_TOLERANCE_PX: f64 = 0.25;

/// Two cut points closer than this are the same point.
const SAME_POINT_M: f64 = 0.01;

/// Chains ways into polylines in member order, reversing ways where needed.
///
/// Ways join where an end of one has exactly the same coordinates as an end of the next (they
/// share an OSM node). The first way of a chain is turned round if only its start meets the next
/// way. A way that meets neither end starts a new chain.
#[must_use]
pub fn chain_ways(ways: &[&[LatLon]]) -> Vec<Vec<LatLon>> {
    let mut chains = Vec::new();
    let mut current: Vec<LatLon> = Vec::new();
    let mut ways_in_current = 0;
    for &way in ways {
        let (Some(&first), Some(&last)) = (way.first(), way.last()) else {
            continue;
        };
        if way.len() < 2 {
            continue;
        }
        if current.is_empty() {
            current.extend_from_slice(way);
            ways_in_current = 1;
            continue;
        }
        if ways_in_current == 1
            && current.last() != Some(&first)
            && current.last() != Some(&last)
            && (current.first() == Some(&first) || current.first() == Some(&last))
        {
            current.reverse();
        }
        if current.last() == Some(&first) {
            current.extend_from_slice(&way[1..]);
        } else if current.last() == Some(&last) {
            current.extend(way.iter().rev().skip(1));
        } else {
            chains.push(std::mem::take(&mut current));
            current.extend_from_slice(way);
            ways_in_current = 0;
        }
        ways_in_current += 1;
    }
    if !current.is_empty() {
        chains.push(current);
    }
    chains
}

/// Straight-line distance in metres between two points.
#[must_use]
pub fn distance_m(a: LatLon, b: LatLon) -> f64 {
    let (a, b) = (Local::from(a), Local::from(b));
    (b.x - a.x).hypot(b.y - a.y)
}

/// A point in metres in a flat projection centred on London's latitude.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Local {
    x: f64,
    y: f64,
}

impl From<LatLon> for Local {
    fn from(ll: LatLon) -> Self {
        let cos = LONDON_LATITUDE.to_radians().cos();
        Self {
            x: ll.lon * METRES_PER_DEGREE * cos,
            y: ll.lat * METRES_PER_DEGREE,
        }
    }
}

/// Where a point lands on a [`Track`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    /// Index of the segment it lands on (from point `segment` to `segment + 1`).
    pub segment: usize,
    /// How far along that segment, 0.0–1.0.
    pub t: f64,
    /// Distance along the track from its start, in metres.
    pub along_m: f64,
    /// Distance from the point to the track, in metres.
    pub distance_m: f64,
    /// The landing point on the track.
    pub point: LatLon,
}

/// A polyline of track, with distances along it measured once.
#[derive(Debug, Clone)]
pub struct Track {
    points: Vec<LatLon>,
    local: Vec<Local>,
    along: Vec<f64>,
}

impl Track {
    /// Wraps a polyline.
    #[must_use]
    pub fn new(points: Vec<LatLon>) -> Self {
        let local: Vec<Local> = points.iter().copied().map(Local::from).collect();
        let mut along = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (i, p) in local.iter().enumerate() {
            if i > 0 {
                total += (p.x - local[i - 1].x).hypot(p.y - local[i - 1].y);
            }
            along.push(total);
        }
        Self {
            points,
            local,
            along,
        }
    }

    /// Returns the track's points.
    #[must_use]
    pub fn points(&self) -> &[LatLon] {
        &self.points
    }

    /// Returns the track's length in metres.
    #[must_use]
    pub fn length_m(&self) -> f64 {
        self.along.last().copied().unwrap_or_default()
    }

    /// Returns where `p` lands on the track overall, or `None` for a track of fewer than 2 points.
    #[must_use]
    pub fn nearest(&self, p: LatLon) -> Option<Snap> {
        (0..self.points.len().saturating_sub(1))
            .map(|i| self.snap_to_segment(i, p))
            .min_by(|x, y| x.distance_m.total_cmp(&y.distance_m))
    }

    /// Returns one snap per *pass* of the track near `p`: each run of consecutive segments
    /// within `within_m` of it gives its closest point. A track looping past `p` twice gives two.
    #[must_use]
    pub fn passes(&self, p: LatLon, within_m: f64) -> Vec<Snap> {
        let mut passes = Vec::new();
        let mut best: Option<Snap> = None;
        for i in 0..self.points.len().saturating_sub(1) {
            let snap = self.snap_to_segment(i, p);
            if snap.distance_m <= within_m {
                if best.is_none_or(|b| snap.distance_m < b.distance_m) {
                    best = Some(snap);
                }
            } else if let Some(b) = best.take() {
                passes.push(b);
            }
        }
        passes.extend(best);
        passes
    }

    /// Returns the track's first (`at_end == false`) or last point as a snap of `p`.
    #[must_use]
    pub fn end_snap(&self, p: LatLon, at_end: bool) -> Option<Snap> {
        let n = self.points.len();
        if n < 2 {
            return None;
        }
        let (segment, t, i) = if at_end {
            (n - 2, 1.0, n - 1)
        } else {
            (0, 0.0, 0)
        };
        Some(Snap {
            segment,
            t,
            along_m: self.along[i],
            distance_m: distance_m(p, self.points[i]),
            point: self.points[i],
        })
    }

    /// Returns the track between two snaps, running from `from` to `to`, starting and ending
    /// exactly at their landing points.
    #[must_use]
    pub fn cut(&self, from: &Snap, to: &Snap) -> Vec<LatLon> {
        if from.along_m > to.along_m {
            let mut reversed = self.cut(to, from);
            reversed.reverse();
            return reversed;
        }
        let mut out = vec![from.point];
        out.extend_from_slice(&self.points[from.segment + 1..=to.segment.max(from.segment)]);
        out.push(to.point);
        out.dedup_by(|b, a| distance_m(*a, *b) < SAME_POINT_M);
        out
    }

    fn snap_to_segment(&self, segment: usize, target: LatLon) -> Snap {
        let (start, end) = (self.local[segment], self.local[segment + 1]);
        let here = Local::from(target);
        let (dx, dy) = (end.x - start.x, end.y - start.y);
        let length_sq = dx * dx + dy * dy;
        let fraction = if length_sq == 0.0 {
            0.0
        } else {
            (((here.x - start.x) * dx + (here.y - start.y) * dy) / length_sq).clamp(0.0, 1.0)
        };
        let foot = Local {
            x: start.x + fraction * dx,
            y: start.y + fraction * dy,
        };
        let (from, to) = (self.points[segment], self.points[segment + 1]);
        Snap {
            segment,
            t: fraction,
            along_m: self.along[segment] + fraction * length_sq.sqrt(),
            distance_m: (here.x - foot.x).hypot(here.y - foot.y),
            point: LatLon {
                lat: from.lat + fraction * (to.lat - from.lat),
                lon: from.lon + fraction * (to.lon - from.lon),
            },
        }
    }
}

/// Moves a path's ends onto `a` and `b`, spreading the shift along it by distance.
///
/// Point k at distance `s` along a path of length `L` moves by `(1 − s/L)·(a − start) +
/// (s/L)·(b − end)`: the start lands on `a`, the end on `b`, and the middle bends smoothly.
#[must_use]
pub fn warp_join(path: &[LatLon], a: LatLon, b: LatLon) -> Vec<LatLon> {
    let (Some(&start), Some(&end)) = (path.first(), path.last()) else {
        return vec![a, b];
    };
    let track = Track::new(path.to_vec());
    let length = track.length_m();
    if path.len() < 2 || length == 0.0 {
        return vec![a, b];
    }
    // How far each end has to move, in degrees: the warp is linear, so degrees work directly.
    let move_start = LatLon {
        lat: a.lat - start.lat,
        lon: a.lon - start.lon,
    };
    let move_end = LatLon {
        lat: b.lat - end.lat,
        lon: b.lon - end.lon,
    };
    path.iter()
        .zip(&track.along)
        .map(|(p, s)| {
            let f = s / length;
            LatLon {
                lat: p.lat + (1.0 - f) * move_start.lat + f * move_end.lat,
                lon: p.lon + (1.0 - f) * move_start.lon + f * move_end.lon,
            }
        })
        .collect()
}

/// How one edge was drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Following the track of an OSM route.
    Curved(Curve),
    /// As a straight segment.
    Straight(Fallback),
}

/// Details of an edge drawn along OSM track.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// The OSM route relation it was cut from.
    pub relation: u64,
    /// The curve's length over the straight distance between the stations.
    pub ratio: f64,
    /// How far each station was from the track, in metres.
    pub snap_m: [f64; 2],
    /// `true` if the route stops at both stations one after the other; `false` if no route did
    /// and any route of the line was used.
    pub served: bool,
    /// `true` if a station was snapped to the end of the track by its route's own stop.
    pub terminus: bool,
    /// Largest turn, in degrees, that bending the ends onto the stations gave the end segments.
    pub end_turn_deg: f64,
    /// The line whose route was used, if not the edge's own: lines that share track (see
    /// [`Line::shares_track_with`]) may borrow each other's routes when their own give no curve.
    pub borrowed_from: Option<Line>,
}

/// Why an edge kept its straight segment.
#[derive(Debug, Clone, PartialEq)]
pub enum Fallback {
    /// No route of the line has track within reach of both stations.
    NoTrack,
    /// The best curve detours past another station of the line, so it took the wrong way.
    Detour {
        /// The route it would have come from.
        relation: u64,
        /// Its length over the straight distance.
        ratio: f64,
        /// The station it passes.
        past: StationId,
    },
    /// The stations snapped so far from the track, compared with the curve's length, that the
    /// curve would be mostly invented.
    ShortEdge {
        /// The larger snap distance, in metres.
        snap_m: f64,
        /// The curve's length, in metres.
        curve_m: f64,
    },
}

/// The outcome for one edge.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeReport {
    /// The edge's line.
    pub line: Line,
    /// One end.
    pub a: StationId,
    /// The other end.
    pub b: StationId,
    /// Straight distance between the stations, in metres.
    pub straight_m: f64,
    /// What happened.
    pub outcome: Outcome,
}

/// Replaces every edge's path with the OSM track between its stations, where it can be found.
///
/// Paths are rebuilt from the station positions, so curving an already-curved network gives the
/// same result. Returns the new network and one report per edge, in edge order.
#[must_use]
pub fn curve_network(network: &Network, osm: &OsmSnapshot) -> (Network, Vec<EdgeReport>) {
    let mut edges = Vec::with_capacity(network.edges().len());
    let mut reports = Vec::with_capacity(network.edges().len());
    let stations_of = |line: Line| -> Vec<&Station> {
        network
            .stations()
            .iter()
            .filter(|s| s.lines.contains(&line))
            .collect()
    };
    // Every line's routes, each with its stops mapped to that line's stations.
    let prepared: Vec<(Line, Vec<PreparedRoute<'_>>)> = Line::ALL
        .into_iter()
        .map(|line| {
            let stations = stations_of(line);
            let routes = osm
                .routes_of(line)
                .filter(|r| r.is_service())
                .map(|r| PreparedRoute::new(r, osm, &stations))
                .collect();
            (line, routes)
        })
        .collect();
    for (line, routes) in &prepared {
        let line = *line;
        let stations = stations_of(line);
        let borrowable: Vec<&PreparedRoute<'_>> = prepared
            .iter()
            .filter(|(other, _)| *other != line && line.shares_track_with(*other))
            .flat_map(|(_, routes)| routes)
            .collect();
        for edge in network.edges().iter().filter(|e| e.line == line) {
            let (Some(a), Some(b)) = (network.station(&edge.a), network.station(&edge.b)) else {
                continue;
            };
            let (path, outcome) = curve_edge(a, b, routes, &borrowable, &stations);
            reports.push(EdgeReport {
                line,
                a: edge.a.clone(),
                b: edge.b.clone(),
                straight_m: distance_m(a.pos, b.pos),
                outcome,
            });
            edges.push(Edge {
                line,
                a: edge.a.clone(),
                b: edge.b.clone(),
                path,
            });
        }
    }
    (Network::new(network.stations().to_vec(), edges), reports)
}

/// An OSM route ready for matching: its track chained, its stops mapped to stations.
struct PreparedRoute<'a> {
    route: &'a OsmRoute,
    tracks: Vec<Track>,
    /// Each stop's station, if one of the line's stations is within [`STOP_MATCH_M`].
    stop_stations: Vec<Option<&'a StationId>>,
    /// Station pairs the route stops at one after the other, in the order it runs.
    served: HashSet<(&'a StationId, &'a StationId)>,
}

impl<'a> PreparedRoute<'a> {
    fn new(route: &'a OsmRoute, osm: &OsmSnapshot, stations: &[&'a Station]) -> Self {
        let tracks = chain_ways(&osm.track_of(route))
            .into_iter()
            .map(Track::new)
            .collect();
        let stop_stations: Vec<Option<&StationId>> = route
            .stops
            .iter()
            .map(|stop| {
                stations
                    .iter()
                    .map(|s| (s, distance_m(s.pos, stop.pos)))
                    .filter(|(_, d)| *d <= STOP_MATCH_M)
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .map(|(s, _)| &s.id)
            })
            .collect();
        let mut sequence: Vec<&StationId> = stop_stations.iter().flatten().copied().collect();
        sequence.dedup();
        let served = sequence.windows(2).map(|w| (w[0], w[1])).collect();
        Self {
            route,
            tracks,
            stop_stations,
            served,
        }
    }

    /// `true` unless the route has stops for `station` and none is on `track` near `snap` (see
    /// [`STOP_ON_TRACK_M`] and [`STOP_REACH_M`]): a route's own stops show where its track runs.
    fn stops_near(&self, track: &Track, snap: &Snap, station: &Station) -> bool {
        let mut stops = self
            .route
            .stops
            .iter()
            .zip(&self.stop_stations)
            .filter(|(_, id)| **id == Some(&station.id))
            .map(|(stop, _)| stop.pos)
            .peekable();
        if stops.peek().is_none() {
            return true;
        }
        stops.any(|pos| {
            track
                .passes(pos, STOP_ON_TRACK_M)
                .iter()
                .any(|s| (s.along_m - snap.along_m).abs() <= STOP_REACH_M)
        })
    }

    /// `true` if the route stops at `from` and then at `to`.
    fn runs(&self, from: &StationId, to: &StationId) -> bool {
        self.served.contains(&(from, to))
    }

    /// Snaps for `station` on `track`: every pass within [`SNAP_MAX_M`], plus a track end that
    /// one of this route's stops for that station sits on (rule for termini).
    fn snaps(&self, track: &Track, station: &Station) -> (Vec<Snap>, bool) {
        let mut snaps = track.passes(station.pos, SNAP_MAX_M);
        let mut terminus = false;
        for at_end in [false, true] {
            let Some(end) = track.end_snap(station.pos, at_end) else {
                continue;
            };
            let has_stop = self
                .route
                .stops
                .iter()
                .zip(&self.stop_stations)
                .any(|(stop, id)| {
                    *id == Some(&station.id) && distance_m(stop.pos, end.point) <= TERMINUS_STOP_M
                });
            let known = snaps.iter().any(|s| (s.along_m - end.along_m).abs() < 1.0);
            if has_stop && !known {
                snaps.push(end);
                terminus = true;
            }
        }
        (snaps, terminus)
    }
}

/// One way to draw an edge: a cut of one track of one route.
struct Candidate<'r, 'a> {
    route: &'r PreparedRoute<'a>,
    track: &'r Track,
    from: Snap,
    to: Snap,
    length_m: f64,
    ratio: f64,
    max_snap_m: f64,
    terminus: bool,
}

/// Groups of routes to try for an edge, in order; the first group giving any candidate is used.
///
/// Each OSM route holds the track for one direction of travel, and the two directions' tracks
/// can run tens of metres apart. Taking every edge's curve from routes running the same way
/// (lower station id to higher) puts lines that share track on the same running track, so their
/// curves coincide and can be drawn side by side (M7). Then the other way; then routes of lines
/// sharing track that serve the edge; then, unserved, any route of the line.
fn route_pools<'r, 'a>(
    a: &StationId,
    b: &StationId,
    own: &'r [PreparedRoute<'a>],
    borrowable: &[&'r PreparedRoute<'a>],
) -> Vec<(Vec<&'r PreparedRoute<'a>>, bool)> {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    let own_refs: Vec<&PreparedRoute<'a>> = own.iter().collect();
    let running = |routes: &[&'r PreparedRoute<'a>], from: &StationId, to: &StationId| {
        routes
            .iter()
            .copied()
            .filter(|r| r.runs(from, to))
            .collect::<Vec<_>>()
    };
    vec![
        (running(&own_refs, first, second), true),
        (running(&own_refs, second, first), true),
        (running(borrowable, first, second), true),
        (running(borrowable, second, first), true),
        (own_refs, false),
    ]
}

fn curve_edge(
    a: &Station,
    b: &Station,
    own: &[PreparedRoute<'_>],
    borrowable: &[&PreparedRoute<'_>],
    stations: &[&Station],
) -> (Vec<LatLon>, Outcome) {
    let straight = vec![a.pos, b.pos];
    let straight_m = distance_m(a.pos, b.pos);
    let Some((candidates, served)) = route_pools(&a.id, &b.id, own, borrowable)
        .into_iter()
        .map(|(pool, served)| {
            let candidates: Vec<Candidate<'_, '_>> = pool
                .into_iter()
                .flat_map(|route| route.tracks.iter().map(move |track| (route, track)))
                .filter_map(|(route, track)| candidate(route, track, a, b, straight_m))
                .collect();
            (candidates, served)
        })
        .find(|(candidates, _)| !candidates.is_empty())
    else {
        return (straight, Outcome::Straight(Fallback::NoTrack));
    };
    let own_line = own.first().map(|r| r.route.line);
    // A cut shorter than the straight line isn't a more direct track: its stations snapped far
    // from it (a partial piece of track, say). Such cuts stay eligible but don't narrow the window.
    let best_ratio = candidates
        .iter()
        .map(|c| c.ratio)
        .filter(|r| *r >= 1.0)
        .min_by(f64::total_cmp)
        .unwrap_or(1.0);
    let mut limit = best_ratio + RATIO_SLACK;
    if best_ratio <= DETOUR_RATIO {
        limit = limit.min(DETOUR_RATIO);
    }
    let Some(best) = candidates
        .into_iter()
        .filter(|c| c.ratio <= limit + 1e-9)
        .min_by(|x, y| {
            x.max_snap_m
                .total_cmp(&y.max_snap_m)
                .then((x.ratio - 1.0).abs().total_cmp(&(y.ratio - 1.0).abs()))
                .then(x.route.route.id.cmp(&y.route.route.id))
        })
    else {
        return (straight, Outcome::Straight(Fallback::NoTrack));
    };

    if best.max_snap_m / best.length_m > MAX_SNAP_SHARE {
        let fallback = Fallback::ShortEdge {
            snap_m: best.max_snap_m,
            curve_m: best.length_m,
        };
        return (straight, Outcome::Straight(fallback));
    }

    let cut = best.track.cut(&best.from, &best.to);
    if best.ratio > DETOUR_RATIO {
        let along = Track::new(cut.clone());
        let past = stations
            .iter()
            .filter(|s| s.id != a.id && s.id != b.id)
            .find(|s| {
                along
                    .nearest(s.pos)
                    .is_some_and(|n| n.distance_m <= DETOUR_STATION_M)
            });
        if let Some(past) = past {
            let fallback = Fallback::Detour {
                relation: best.route.route.id,
                ratio: best.ratio,
                past: past.id.clone(),
            };
            return (straight, Outcome::Straight(fallback));
        }
    }

    let warped = warp_join(&cut, a.pos, b.pos);
    let curve = Curve {
        relation: best.route.route.id,
        ratio: best.ratio,
        snap_m: [best.from.distance_m, best.to.distance_m],
        served,
        terminus: best.terminus,
        end_turn_deg: end_turn_deg(&cut, &warped),
        borrowed_from: Some(best.route.route.line).filter(|l| Some(*l) != own_line),
    };
    (thin(&warped), Outcome::Curved(curve))
}

/// The cut of `track` between the closest-together passes of `a` and `b`, if both are near it.
fn candidate<'r, 'a>(
    route: &'r PreparedRoute<'a>,
    track: &'r Track,
    a: &Station,
    b: &Station,
    straight_m: f64,
) -> Option<Candidate<'r, 'a>> {
    let (snaps_a, terminus_a) = route.snaps(track, a);
    let (snaps_b, terminus_b) = route.snaps(track, b);
    let (from, to) = snaps_a
        .iter()
        .flat_map(|sa| snaps_b.iter().map(move |sb| (*sa, *sb)))
        .filter(|(sa, sb)| (sa.along_m - sb.along_m).abs() >= 1.0)
        .min_by(|(a1, b1), (a2, b2)| {
            let gap = |x: &Snap, y: &Snap| (x.along_m - y.along_m).abs();
            let worst = |x: &Snap, y: &Snap| x.distance_m.max(y.distance_m);
            gap(a1, b1)
                .total_cmp(&gap(a2, b2))
                .then(worst(a1, b1).total_cmp(&worst(a2, b2)))
        })?;
    if !route.stops_near(track, &from, a) || !route.stops_near(track, &to, b) {
        return None;
    }
    let length_m = (from.along_m - to.along_m).abs();
    let is_end = |s: &Snap| s.distance_m > SNAP_MAX_M;
    Some(Candidate {
        route,
        track,
        from,
        to,
        length_m,
        ratio: if straight_m > 0.0 {
            length_m / straight_m
        } else {
            f64::INFINITY
        },
        max_snap_m: from.distance_m.max(to.distance_m),
        terminus: (terminus_a && is_end(&from)) || (terminus_b && is_end(&to)),
    })
}

/// The largest change of direction, in degrees, of the first or last segment after warping.
fn end_turn_deg(before: &[LatLon], after: &[LatLon]) -> f64 {
    let heading = |p: LatLon, q: LatLon| {
        let (p, q) = (Local::from(p), Local::from(q));
        (q.y - p.y).atan2(q.x - p.x)
    };
    let turn = |x: f64, y: f64| {
        let d = (x - y).to_degrees().rem_euclid(360.0);
        d.min(360.0 - d)
    };
    let n = before.len().min(after.len());
    if n < 2 {
        return 0.0;
    }
    let first = turn(heading(before[0], before[1]), heading(after[0], after[1]));
    let last = turn(
        heading(before[n - 2], before[n - 1]),
        heading(after[n - 2], after[n - 1]),
    );
    first.max(last)
}

/// Drops points that add less than [`STORED_TOLERANCE_PX`] of detail at the deepest zoom, and
/// rounds the rest to OSM's own precision (7 decimal places, about 1 cm) so the stored file
/// stays small. The ends are the stations' own coordinates and are kept exactly.
fn thin(path: &[LatLon]) -> Vec<LatLon> {
    let world: Vec<WorldPx> = path
        .iter()
        .map(|&ll| crate::project(ll, crate::MAX_ZOOM))
        .collect();
    let kept = crate::simplify(&world, STORED_TOLERANCE_PX);
    let last = path.len().saturating_sub(1);
    kept.into_iter()
        .map(|i| {
            if i == 0 || i == last {
                path[i]
            } else {
                LatLon {
                    lat: round7(path[i].lat),
                    lon: round7(path[i].lon),
                }
            }
        })
        .collect()
}

/// Rounds to 7 decimal places.
fn round7(degrees: f64) -> f64 {
    (degrees * 1e7).round() / 1e7
}
