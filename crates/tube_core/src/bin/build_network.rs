//! Builds `data/network.json`: stations and edges from TfL, track curves from OpenStreetMap.
//!
//! ```text
//! cargo run -p tube_core --bin build_network                  # TfL + the committed OSM snapshot
//! cargo run -p tube_core --bin build_network -- --offline     # re-curve the committed network
//! cargo run -p tube_core --bin build_network -- --refresh-osm # fetch OSM again, then build
//! cargo run -p tube_core --bin build_network -- --routes DIR  # keep TfL's answers in DIR
//! cargo run -p tube_core --bin build_network -- --refresh-osm --overpass-answer FILE
//! cargo run -p tube_core --bin build_network -- --refresh-osm --new-routes-only
//! ```
//!
//! The OSM snapshot `data/osm/routes.json` keeps builds repeatable: OSM's routes are edited
//! often, so only `--refresh-osm` fetches them (creating the snapshot the first time), and it
//! reports what changed. Set `TFL_APP_KEY` to use a TfL key; without one the 38 TfL requests (two
//! route sequences for each of the 19 lines, one a second) stay under the anonymous limit of about
//! 50 a minute. With `--routes DIR`, each route sequence is read from
//! `DIR/route_<line>_<direction>.json` when that file exists, and saved there when fetched, so a
//! rebuild needs no TfL requests. With `--overpass-answer FILE`, `--refresh-osm` takes the list
//! of route relations from a saved Overpass answer to [`routes_query`] instead of asking the
//! Overpass servers, which are often all busy; the relations themselves still come from the OSM
//! API. With `--new-routes-only`, `--refresh-osm` fetches only the relations the snapshot doesn't
//! hold yet and keeps the others as they are, for example to add a line without picking up
//! unrelated OSM edits.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use tube_core::{
    Client, Direction, EdgeReport, Fallback, LatLon, Line, Network, OsmRoute, OsmSnapshot, OsmWay,
    Outcome, RouteSequence, StationId, Track, curve_network, parse_full_relation,
    parse_line_strings, parse_route_ids, parse_route_sequence, routes_query,
};

/// Identifies this tool to TfL, Overpass and OpenStreetMap, as all three ask.
const USER_AGENT: &str = "tfl-gpui/0.1";

/// Pause between requests: far below TfL's anonymous limit (reportedly ~50/min) and gentle on
/// the OSM API, whose usage policy asks for moderate, single-threaded use.
const REQUEST_PAUSE: Duration = Duration::from_secs(1);

/// Give up on one OSM request after this long.
const OSM_TIMEOUT: Duration = Duration::from_secs(120);

/// How close (in degrees, ~1 m at London's latitude) a station must be to a `lineStrings` point to
/// count as the same point. TfL's line strings reuse station coordinates, so they normally match
/// exactly; a bigger gap means the data or the parsing is off.
const LINE_STRING_TOLERANCE_DEG: f64 = 1e-5;

/// Overpass servers to ask for the list of route relations, in order. The main server is often
/// at capacity; the list is small, so any mirror will do.
const OVERPASS_SERVERS: [&str; 4] = [
    "https://overpass-api.de/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
];

/// Pause before asking the next Overpass server, doubled after each failure.
const OVERPASS_BACKOFF: Duration = Duration::from_secs(5);

/// Where each relation's members are fetched from, with coordinates and stop names.
const OSM_API: &str = "https://api.openstreetmap.org/api/0.6";

/// How many times to retry an OSM API request that failed with a busy or server-error status.
const OSM_RETRIES: u32 = 3;

/// A rebuilt curve that moved further than this from the previous build is listed.
const MOVED_M: f64 = 20.0;

/// How many moved curves to list, worst first.
const MOVES_SHOWN: usize = 20;

/// Curves detouring more than this are listed so they can be checked by eye.
const LONG_RATIO: f64 = 1.6;

/// Bending a curve's end more than this onto a station is suspicious.
const SHARP_TURN_DEG: f64 = 90.0;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let mut offline = false;
    let mut refresh_osm = false;
    let mut routes_dir = None;
    let mut overpass_answer = None;
    let mut new_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--offline" => offline = true,
            "--refresh-osm" => refresh_osm = true,
            "--new-routes-only" => new_only = true,
            "--routes" => {
                routes_dir = Some(PathBuf::from(
                    args.next().context("--routes needs a directory")?,
                ));
            }
            "--overpass-answer" => {
                overpass_answer = Some(PathBuf::from(
                    args.next().context("--overpass-answer needs a file")?,
                ));
            }
            other => bail!(
                "unknown option {other}; expected --offline, --refresh-osm, --routes DIR, \
                 --overpass-answer FILE or --new-routes-only"
            ),
        }
    }
    if new_only && !refresh_osm {
        bail!("--new-routes-only only makes sense with --refresh-osm");
    }

    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let network_path = data.join("network.json");
    let osm_path = data.join("osm/routes.json");
    let previous = Network::load(&network_path)
        .inspect_err(|error| tracing::warn!(%error, "no previous network to compare with"))
        .ok();

    let network = if offline {
        Network::load(&network_path)
            .with_context(|| format!("--offline needs a readable {}", network_path.display()))?
    } else {
        fetch_tfl_network(routes_dir.as_deref())?
    };

    // Only --refresh-osm fetches from OSM: a missing or broken snapshot is an error, never a
    // silent refetch that would replace the committed file.
    let osm = if refresh_osm {
        let old = OsmSnapshot::load(&osm_path)
            .inspect_err(|error| tracing::warn!(%error, "no previous snapshot to compare with"))
            .ok();
        refresh_snapshot(
            old.as_ref(),
            &osm_path,
            overpass_answer.as_deref(),
            new_only,
        )?
    } else {
        OsmSnapshot::load(&osm_path).with_context(|| {
            format!(
                "loading {}; run with --refresh-osm to create it",
                osm_path.display()
            )
        })?
    };

    let (curved, reports) = curve_network(&network, &osm);
    curved
        .save(&network_path)
        .with_context(|| format!("saving {}", network_path.display()))?;

    println!("Wrote {}", network_path.display());
    println!(
        "{} stations, {} edges",
        curved.stations().len(),
        curved.edges().len()
    );
    print_report(&curved, &reports);
    if let Some(previous) = &previous {
        print_moves(previous, &curved);
    }
    Ok(())
}

/// Fetches every OSM route again (with `new_only`, only those `previous` doesn't hold), reports
/// what changed since `previous`, and saves the result to `path`.
fn refresh_snapshot(
    previous: Option<&OsmSnapshot>,
    path: &Path,
    overpass_answer: Option<&Path>,
    new_only: bool,
) -> anyhow::Result<OsmSnapshot> {
    let ids = previous.map(|s| s.routes().iter().map(|r| r.id).collect());
    let keep = if new_only {
        Some(previous.context("--new-routes-only needs a previous snapshot")?)
    } else {
        None
    };
    let fresh = fetch_osm(ids, overpass_answer, keep)?;
    if let Some(old) = previous {
        print_osm_changes(old, &fresh);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fresh
        .save(path)
        .with_context(|| format!("saving {}", path.display()))?;
    println!("Wrote {} ({} routes)", path.display(), fresh.routes().len());
    Ok(fresh)
}

/// Fetches the 38 route sequences (or reads them from `saved`) and builds the straight-line
/// network from them.
fn fetch_tfl_network(saved: Option<&Path>) -> anyhow::Result<Network> {
    let client = Client::from_env(USER_AGENT);
    let mut routes = Vec::new();
    for line in Line::ALL {
        for direction in Direction::ALL {
            let what = || format!("{} {}", line.id(), direction.as_str());
            let file = saved
                .map(|dir| dir.join(format!("route_{}_{}.json", line.id(), direction.as_str())));
            if let Some(file) = file.as_ref().filter(|f| f.exists()) {
                let json = std::fs::read_to_string(file)
                    .with_context(|| format!("reading {}", file.display()))?;
                let route = parse_route_sequence(&json)
                    .with_context(|| format!("parsing {}", file.display()))?;
                routes.push((line, route));
                continue;
            }
            tracing::info!(
                line = line.id(),
                direction = direction.as_str(),
                "fetching route sequence"
            );
            let json = client
                .route_sequence_json(line, direction)
                .with_context(|| format!("fetching {}", what()))?;
            if let Some(file) = &file {
                std::fs::write(file, &json)
                    .with_context(|| format!("saving {}", file.display()))?;
            }
            let route =
                parse_route_sequence(&json).with_context(|| format!("parsing {}", what()))?;
            routes.push((line, route));
            thread::sleep(REQUEST_PAUSE);
        }
    }
    let network = Network::from_routes(&routes);
    let mismatches = cross_check(&network, &routes)?;
    if mismatches > 0 {
        println!(
            "{mismatches} edge ends weren't found in TfL's lineStrings — see the warnings above"
        );
    }
    Ok(network)
}

/// Checks every edge end against the points of its line's `lineStrings`; returns how many didn't
/// match. A sanity check that stations and line strings agree.
///
/// A station kept for another id ([`Network::same_station`]) has that id's position, so the
/// line's own stop positions for it count too.
fn cross_check(network: &Network, routes: &[(Line, RouteSequence)]) -> anyhow::Result<usize> {
    let mut points: HashMap<Line, Vec<LatLon>> = HashMap::new();
    let mut stops: HashMap<(Line, &str), Vec<LatLon>> = HashMap::new();
    for (line, route) in routes {
        for text in &route.line_strings {
            let polylines = parse_line_strings(text)
                .with_context(|| format!("parsing a {} lineString", line.id()))?;
            points
                .entry(*line)
                .or_default()
                .extend(polylines.into_iter().flatten());
        }
        for stop in route
            .stop_point_sequences
            .iter()
            .flat_map(|s| &s.stop_point)
        {
            stops
                .entry((*line, Network::same_station(&stop.id)))
                .or_default()
                .push(LatLon {
                    lat: stop.lat,
                    lon: stop.lon,
                });
        }
    }

    let mut mismatches = 0;
    for edge in network.edges() {
        let line_points = points.get(&edge.line).map_or(&[][..], Vec::as_slice);
        for end in [&edge.a, &edge.b] {
            let Some(station) = network.station(end) else {
                continue;
            };
            let own = stops
                .get(&(edge.line, end.as_str()))
                .map_or(&[][..], Vec::as_slice);
            let found = line_points.iter().any(|p| {
                std::iter::once(&station.pos).chain(own).any(|pos| {
                    (p.lat - pos.lat).abs() < LINE_STRING_TOLERANCE_DEG
                        && (p.lon - pos.lon).abs() < LINE_STRING_TOLERANCE_DEG
                })
            });
            if !found {
                mismatches += 1;
                tracing::warn!(line = edge.line.id(), station = %station.name, "station not in lineStrings");
            }
        }
    }
    Ok(mismatches)
}

/// Fetches every route relation of our lines from OSM. The list of relations comes from
/// `overpass_answer` if given, otherwise from Overpass; if every server fails, `known_ids` (the
/// previous snapshot's) are used instead. A listed relation that `keep` holds is copied from it
/// rather than fetched. Fails if `overpass_answer` can't be read or parsed, or if a line ends up
/// with no route, for example when the previous snapshot predates it.
fn fetch_osm(
    known_ids: Option<Vec<u64>>,
    overpass_answer: Option<&Path>,
    keep: Option<&OsmSnapshot>,
) -> anyhow::Result<OsmSnapshot> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(OSM_TIMEOUT))
        .build()
        .into();

    // A file the user names must be used: if it can't be read, stop rather than fall back.
    let ids = match overpass_answer {
        Some(file) => read_overpass_answer(file)?,
        None => match fetch_route_ids(&agent) {
            Ok(ids) => ids,
            Err(error) => {
                let ids =
                    known_ids.context("no Overpass server answered and there's no snapshot")?;
                tracing::warn!(%error, "using the route list from the previous snapshot");
                ids
            }
        },
    };
    let mut snapshot = OsmSnapshot::default();
    let mut to_fetch = Vec::new();
    for id in ids {
        match keep.and_then(|old| kept_route(old, id)) {
            Some((route, ways)) => snapshot.insert(route, ways),
            None => to_fetch.push(id),
        }
    }
    if keep.is_some() {
        println!(
            "Kept {} OSM routes from the snapshot",
            snapshot.routes().len()
        );
    }
    println!("Fetching {} OSM routes (one a second)…", to_fetch.len());

    for id in to_fetch {
        let url = format!("{OSM_API}/relation/{id}/full.json");
        tracing::info!(%url, "fetching OSM route");
        let Some(body) = fetch_relation(&agent, &url)? else {
            println!("  relation {id} is gone from OSM; skipped");
            thread::sleep(REQUEST_PAUSE);
            continue;
        };
        let parsed = parse_full_relation(&body, id).with_context(|| format!("parsing {url}"))?;
        if let Some((route, ways)) = parsed {
            snapshot.insert(route, ways);
        } else {
            tracing::warn!(id, "not a route of one of our lines; skipped");
        }
        thread::sleep(REQUEST_PAUSE);
    }
    let missing: Vec<&str> = Line::ALL
        .into_iter()
        .filter(|&line| snapshot.routes_of(line).next().is_none())
        .map(Line::name)
        .collect();
    if !missing.is_empty() {
        bail!("no OSM routes for {}", missing.join(", "));
    }
    Ok(snapshot)
}

/// Returns route `id` and its track ways from `snapshot`, or `None` if it doesn't hold it.
fn kept_route(snapshot: &OsmSnapshot, id: u64) -> Option<(OsmRoute, Vec<OsmWay>)> {
    let route = snapshot.routes().iter().find(|r| r.id == id)?.clone();
    let ways = route
        .ways
        .iter()
        .filter_map(|&way| {
            snapshot.way(way).map(|points| OsmWay {
                id: way,
                points: points.to_vec(),
            })
        })
        .collect();
    Some((route, ways))
}

/// Fetches one relation from the OSM API, retrying busy or failing servers a few times.
/// Returns `None` if the relation no longer exists (deleted, merged or redacted).
fn fetch_relation(agent: &ureq::Agent, url: &str) -> anyhow::Result<Option<String>> {
    let mut attempt = 0;
    loop {
        let answer = agent.get(url).call().and_then(|mut response| {
            response
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_string()
        });
        match answer {
            Ok(body) => return Ok(Some(body)),
            Err(ureq::Error::StatusCode(404 | 410)) => return Ok(None),
            Err(ureq::Error::StatusCode(429 | 500..=599)) if attempt < OSM_RETRIES => {
                attempt += 1;
                let wait = REQUEST_PAUSE * 5 * attempt;
                tracing::warn!(url, attempt, ?wait, "OSM API busy; retrying");
                thread::sleep(wait);
            }
            Err(error) => return Err(error).with_context(|| format!("fetching {url}")),
        }
    }
}

/// Reads the route relation ids from a saved Overpass answer (`--overpass-answer FILE`).
fn read_overpass_answer(file: &Path) -> anyhow::Result<Vec<u64>> {
    let json =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    parse_route_ids(&json).with_context(|| format!("parsing {}", file.display()))
}

/// Asks each Overpass server in turn for the ids of our lines' route relations, waiting longer
/// before each next server.
fn fetch_route_ids(agent: &ureq::Agent) -> anyhow::Result<Vec<u64>> {
    let query = routes_query();
    let mut last_error = None;
    let mut wait = OVERPASS_BACKOFF;
    for (i, server) in OVERPASS_SERVERS.into_iter().enumerate() {
        if i > 0 {
            thread::sleep(wait);
            wait *= 2;
        }
        tracing::info!(server, "listing routes");
        let answer = agent
            .post(server)
            .send_form([("data", query.as_str())])
            .and_then(|mut response| response.body_mut().read_to_string());
        match answer {
            Ok(body) => match parse_route_ids(&body) {
                Ok(ids) if !ids.is_empty() => return Ok(ids),
                Ok(_) => {
                    tracing::warn!(server, "Overpass server listed no routes");
                    last_error = Some(anyhow::anyhow!("{server} listed no routes"));
                }
                Err(error) => {
                    tracing::warn!(server, %error, "Overpass server's answer didn't parse");
                    last_error = Some(error.into());
                }
            },
            Err(error) => {
                tracing::warn!(server, %error, "Overpass server failed");
                last_error = Some(error.into());
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no Overpass servers configured")))
}

/// Lists routes added, removed or edited since the previous snapshot.
fn print_osm_changes(old: &OsmSnapshot, new: &OsmSnapshot) {
    let versions = |s: &OsmSnapshot| -> BTreeMap<u64, (u64, String)> {
        s.routes()
            .iter()
            .map(|r| (r.id, (r.version, r.name.clone())))
            .collect()
    };
    let (old, new) = (versions(old), versions(new));
    println!("OSM changes since the last snapshot:");
    let mut any = false;
    for (id, (version, name)) in &new {
        match old.get(id) {
            None => println!("  added   {id} v{version} {name}"),
            Some((was, _)) if was != version => {
                println!("  edited  {id} v{was} → v{version} {name}");
            }
            Some(_) => continue,
        }
        any = true;
    }
    for (id, (version, name)) in &old {
        if !new.contains_key(id) {
            println!("  removed {id} v{version} {name}");
            any = true;
        }
    }
    if !any {
        println!("  none");
    }
}

/// Prints per-line counts, then every edge worth a look: straight fallbacks, curves taken from a
/// route that doesn't stop at both stations, terminus snaps, long detours, sharp end bends and
/// curves borrowed from another line.
fn print_report(network: &Network, reports: &[EdgeReport]) {
    let name = |id: &StationId| {
        network
            .station(id)
            .map_or_else(|| id.to_string(), |s| s.name.clone())
    };
    let pair = |r: &EdgeReport| format!("{:<20} {} – {}", r.line, name(&r.a), name(&r.b));

    println!("\nTrack curves per line:");
    for line in Line::ALL {
        let of_line: Vec<&EdgeReport> = reports.iter().filter(|r| r.line == line).collect();
        let curved = of_line
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Curved(_)))
            .count();
        println!(
            "  {line:<20} {curved:>3} / {:>3} curved, {:>2} straight",
            of_line.len(),
            of_line.len() - curved
        );
    }

    let mut notes = Vec::new();
    let mut worst_turn: f64 = 0.0;
    for report in reports {
        match &report.outcome {
            Outcome::Straight(Fallback::NoTrack) => {
                notes.push(format!(
                    "straight  {}: no track near both stations",
                    pair(report)
                ));
            }
            Outcome::Straight(Fallback::Detour {
                relation,
                ratio,
                past,
            }) => notes.push(format!(
                "straight  {}: relation {relation} detours ×{ratio:.2} past {}",
                pair(report),
                name(past)
            )),
            Outcome::Straight(Fallback::ShortEdge { snap_m, curve_m }) => notes.push(format!(
                "straight  {}: snapped {snap_m:.0} m for a {curve_m:.0} m curve",
                pair(report)
            )),
            Outcome::Curved(curve) => {
                worst_turn = worst_turn.max(curve.end_turn_deg);
                let mut flags = Vec::new();
                if !curve.served {
                    flags.push("no route stops at both".to_owned());
                }
                if curve.terminus {
                    flags.push(format!(
                        "terminus snap {:.0}/{:.0} m",
                        curve.snap_m[0], curve.snap_m[1]
                    ));
                }
                if curve.ratio > LONG_RATIO {
                    flags.push(format!("long ×{:.2}", curve.ratio));
                }
                if curve.end_turn_deg > SHARP_TURN_DEG {
                    flags.push(format!("end bent {:.0}°", curve.end_turn_deg));
                }
                if let Some(line) = curve.borrowed_from {
                    flags.push(format!("borrowed from {line}"));
                }
                if !flags.is_empty() {
                    notes.push(format!(
                        "curved    {}: relation {}, {}",
                        pair(report),
                        curve.relation,
                        flags.join(", ")
                    ));
                }
            }
        }
    }
    println!("\nEdges worth a look ({}):", notes.len());
    for note in &notes {
        println!("  {note}");
    }
    println!("Largest end bend onto a station: {worst_turn:.0}°");
}

/// Lists edges whose path moved more than [`MOVED_M`] since the previous build, worst first.
fn print_moves(previous: &Network, current: &Network) {
    let name = |id: &StationId| {
        current
            .station(id)
            .map_or_else(|| id.to_string(), |s| s.name.clone())
    };
    let mut moved = Vec::new();
    for edge in current.edges() {
        let Some(old) = previous.path(edge.line, &edge.a, &edge.b) else {
            moved.push((f64::INFINITY, edge));
            continue;
        };
        let shift = hausdorff_m(&old, &edge.path);
        if shift > MOVED_M {
            moved.push((shift, edge));
        }
    }
    moved.sort_by(|x, y| y.0.total_cmp(&x.0));
    println!(
        "\nCurves that moved more than {MOVED_M} m since the last build: {}",
        moved.len()
    );
    if moved.len() > MOVES_SHOWN {
        println!("  (the {MOVES_SHOWN} that moved most)");
    }
    for (shift, edge) in moved.into_iter().take(MOVES_SHOWN) {
        let what = if shift.is_finite() {
            format!("{shift:.0} m")
        } else {
            "new edge".to_owned()
        };
        println!(
            "  {:<20} {} – {}: {what}",
            edge.line,
            name(&edge.a),
            name(&edge.b)
        );
    }
}

/// The furthest any point of one path is from the other path, in metres.
fn hausdorff_m(a: &[LatLon], b: &[LatLon]) -> f64 {
    let one_way = |from: &[LatLon], to: &[LatLon]| {
        let track = Track::new(to.to_vec());
        from.iter()
            .filter_map(|&p| track.nearest(p))
            .map(|s| s.distance_m)
            .fold(0.0, f64::max)
    };
    one_way(a, b).max(one_way(b, a))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `text` to a file of its own in the temp folder and returns its path.
    fn temp_file(name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tfl-gpui-{}-{name}", std::process::id()));
        std::fs::write(&path, text).expect("the temp folder is writable");
        path
    }

    #[test]
    fn overpass_answer_gives_its_route_ids() {
        let path = temp_file(
            "answer.json",
            r#"{"elements":[{"type":"relation","id":7},{"type":"relation","id":3}]}"#,
        );
        let ids = read_overpass_answer(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(ids.expect("a valid answer"), [3, 7]);
    }

    #[test]
    fn kept_routes_carry_their_ways() {
        let mut old = OsmSnapshot::default();
        let point = |lat| LatLon { lat, lon: -0.1 };
        let route = OsmRoute {
            id: 7,
            version: 3,
            line: Line::Dlr,
            name: "DLR: Bank → Lewisham".to_owned(),
            ways: vec![11, 12],
            stops: Vec::new(),
        };
        let ways = [
            OsmWay {
                id: 11,
                points: vec![point(51.50), point(51.49)],
            },
            OsmWay {
                id: 12,
                points: vec![point(51.49), point(51.48)],
            },
        ];
        old.insert(route.clone(), ways.clone());
        let (kept, kept_ways) = kept_route(&old, 7).expect("route 7 is in the snapshot");
        assert_eq!(kept, route);
        assert_eq!(kept_ways, ways);
        assert!(kept_route(&old, 8).is_none());
    }

    #[test]
    fn missing_overpass_answer_is_an_error() {
        let path = std::env::temp_dir().join("tfl-gpui-no-such-answer.jsn");
        let error = read_overpass_answer(&path).expect_err("no such file");
        assert!(format!("{error:#}").contains("reading"), "{error:#}");
    }

    #[test]
    fn unparsable_overpass_answer_is_an_error() {
        let path = temp_file("broken.json", "not json");
        let result = read_overpass_answer(&path);
        let _ = std::fs::remove_file(&path);
        let error = result.expect_err("not an Overpass answer");
        assert!(format!("{error:#}").contains("parsing"), "{error:#}");
    }
}
