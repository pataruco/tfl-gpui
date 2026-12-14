//! Builds `data/network.json`: stations and edges from TfL, track curves from OpenStreetMap.
//!
//! ```text
//! cargo run -p tube_core --bin build_network                  # TfL + the committed OSM snapshot
//! cargo run -p tube_core --bin build_network -- --offline     # re-curve the committed network
//! cargo run -p tube_core --bin build_network -- --refresh-osm # fetch OSM again, then build
//! ```
//!
//! The OSM snapshot `data/osm/routes.json` keeps builds repeatable: OSM's Tube routes are edited
//! often, so only `--refresh-osm` fetches them (creating the snapshot the first time), and it
//! reports what changed. Set `TFL_APP_KEY`
//! to use a TfL key; without one the 22 TfL requests stay well under the anonymous limit.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use tube_core::{
    Client, Direction, EdgeReport, Fallback, LatLon, Line, Network, OsmSnapshot, Outcome,
    RouteSequence, StationId, Track, curve_network, parse_full_relation, parse_line_strings,
    parse_route_ids,
};

/// Identifies this tool to TfL and OpenStreetMap, as both ask.
const USER_AGENT: &str = "tfl-gpui-build_network/0.1 (+https://github.com/pataruco/tfl-gpui)";

/// Pause between requests: far below TfL's anonymous limit (reportedly ~50/min) and gentle on
/// the OSM API, whose usage policy asks for moderate, single-threaded use.
const REQUEST_PAUSE: Duration = Duration::from_secs(1);

/// Give up on one OSM request after this long.
const OSM_TIMEOUT: Duration = Duration::from_secs(120);

/// How close (in degrees, ~1 m at London's latitude) a station must be to a `lineStrings` point to
/// count as the same point. TfL's line strings reuse station coordinates, so they normally match
/// exactly; a bigger gap means the data or the parsing is off.
const LINE_STRING_TOLERANCE_DEG: f64 = 1e-5;

/// Overpass servers to ask for the list of Tube route relations, in order. The main server is
/// often at capacity; the list is tiny, so any mirror will do.
const OVERPASS_SERVERS: [&str; 3] = [
    "https://overpass-api.de/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
];

/// Overpass query listing every London Underground route relation, tags only (no geometry).
const ROUTES_QUERY: &str = r#"[out:json][timeout:60];relation["route"="subway"]["network"="London Underground"];out tags;"#;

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
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--offline" => offline = true,
            "--refresh-osm" => refresh_osm = true,
            other => bail!("unknown option {other}; expected --offline or --refresh-osm"),
        }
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
        fetch_tfl_network()?
    };

    // Only --refresh-osm fetches from OSM: a missing or broken snapshot is an error, never a
    // silent refetch that would replace the committed file.
    let osm = if refresh_osm {
        let old = OsmSnapshot::load(&osm_path)
            .inspect_err(|error| tracing::warn!(%error, "no previous snapshot to compare with"))
            .ok();
        refresh_snapshot(old.as_ref(), &osm_path)?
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

/// Fetches every OSM route again, reports what changed since `previous`, and saves the result
/// to `path`.
fn refresh_snapshot(previous: Option<&OsmSnapshot>, path: &Path) -> anyhow::Result<OsmSnapshot> {
    let ids = previous.map(|s| s.routes().iter().map(|r| r.id).collect());
    let fresh = fetch_osm(ids)?;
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

/// Fetches the 22 route sequences and builds the straight-line network from them.
fn fetch_tfl_network() -> anyhow::Result<Network> {
    let client = Client::from_env(USER_AGENT);
    let mut routes = Vec::new();
    for line in Line::ALL {
        for direction in Direction::ALL {
            tracing::info!(
                line = line.id(),
                direction = direction.as_str(),
                "fetching route sequence"
            );
            let route = client
                .route_sequence(line, direction)
                .with_context(|| format!("fetching {} {}", line.id(), direction.as_str()))?;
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
fn cross_check(network: &Network, routes: &[(Line, RouteSequence)]) -> anyhow::Result<usize> {
    let mut points: HashMap<Line, Vec<LatLon>> = HashMap::new();
    for (line, route) in routes {
        for text in &route.line_strings {
            let polylines = parse_line_strings(text)
                .with_context(|| format!("parsing a {} lineString", line.id()))?;
            points
                .entry(*line)
                .or_default()
                .extend(polylines.into_iter().flatten());
        }
    }

    let mut mismatches = 0;
    for edge in network.edges() {
        let line_points = points.get(&edge.line).map_or(&[][..], Vec::as_slice);
        for end in [&edge.a, &edge.b] {
            let Some(station) = network.station(end) else {
                continue;
            };
            let found = line_points.iter().any(|p| {
                (p.lat - station.pos.lat).abs() < LINE_STRING_TOLERANCE_DEG
                    && (p.lon - station.pos.lon).abs() < LINE_STRING_TOLERANCE_DEG
            });
            if !found {
                mismatches += 1;
                tracing::warn!(line = edge.line.id(), station = %station.name, "station not in lineStrings");
            }
        }
    }
    Ok(mismatches)
}

/// Fetches every Tube route relation from OSM. The list of relations comes from Overpass; if
/// every server fails, `known_ids` (the previous snapshot's) are used instead.
fn fetch_osm(known_ids: Option<Vec<u64>>) -> anyhow::Result<OsmSnapshot> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(OSM_TIMEOUT))
        .build()
        .into();

    let ids = match fetch_route_ids(&agent) {
        Ok(ids) => ids,
        Err(error) => {
            let ids = known_ids.context("no Overpass server answered and there's no snapshot")?;
            tracing::warn!(%error, "using the route list from the previous snapshot");
            ids
        }
    };
    println!("Fetching {} OSM routes (one a second)…", ids.len());

    let mut snapshot = OsmSnapshot::default();
    for id in ids {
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
            tracing::warn!(id, "not a Tube route; skipped");
        }
        thread::sleep(REQUEST_PAUSE);
    }
    Ok(snapshot)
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

/// Asks each Overpass server in turn for the ids of the Tube route relations.
fn fetch_route_ids(agent: &ureq::Agent) -> anyhow::Result<Vec<u64>> {
    let mut last_error = None;
    for server in OVERPASS_SERVERS {
        tracing::info!(server, "listing Tube routes");
        let answer = agent
            .post(server)
            .send_form([("data", ROUTES_QUERY)])
            .and_then(|mut response| response.body_mut().read_to_string());
        match answer {
            Ok(body) => match parse_route_ids(&body) {
                Ok(ids) if !ids.is_empty() => return Ok(ids),
                Ok(_) => last_error = Some(anyhow::anyhow!("{server} listed no routes")),
                Err(error) => last_error = Some(error.into()),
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
        println!("  {line:<20} {curved:>3} / {:>3} curved", of_line.len());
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
