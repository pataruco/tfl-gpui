//! Builds `data/network.json` from TfL's route sequences for all 11 Tube lines.
//!
//! Run it rarely (when the network changes): `cargo run -p tube_core --bin build_network`.
//! Set `TFL_APP_KEY` to use a TfL key; without one the 22 requests stay well under the anonymous limit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use tube_core::{Client, Direction, LatLon, Line, Network, RouteSequence, parse_line_strings};

/// Identifies this app to TfL, as their API guidance asks.
const USER_AGENT: &str = "tfl-gpui/0.1 (+https://github.com/pataruco/tfl-gpui)";

/// Pause between requests. 22 requests a second apart stay far below TfL's anonymous limit
/// (reportedly ~50/min); shortening it risks HTTP 429 without a key.
const REQUEST_PAUSE: Duration = Duration::from_secs(1);

/// How close (in degrees, ~1 m at London's latitude) a station must be to a `lineStrings` point to
/// count as the same point. TfL's line strings reuse station coordinates, so they normally match
/// exactly; a bigger gap means the data or the parsing is off.
const LINE_STRING_TOLERANCE_DEG: f64 = 1e-5;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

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

    let output = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    network
        .save(&output)
        .with_context(|| format!("saving {}", output.display()))?;

    println!("Wrote {}", output.display());
    println!(
        "{} stations, {} edges",
        network.stations().len(),
        network.edges().len()
    );
    for line in Line::ALL {
        let edges = network.edges().iter().filter(|e| e.line == line).count();
        println!("  {line:<20} {edges:>3} edges");
    }
    if mismatches > 0 {
        println!(
            "{mismatches} edge ends weren't found in TfL's lineStrings — see the warnings above"
        );
    }
    Ok(())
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
