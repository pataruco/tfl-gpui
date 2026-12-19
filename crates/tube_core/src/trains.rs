//! Turns TfL arrival predictions into trains and estimates where each one is.
//!
//! TfL publishes predictions, not positions: every train appears once per station it's heading
//! for. [`group_trains`] works out which predictions belong to the same train, and [`place`]
//! puts each train on the track using its `currentLocation` text and how soon it's due.

use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;

use crate::location::normalise_location;
use crate::{Line, Location, NameIndex, Network, Prediction, StationId, parse_location};

/// Seconds-to-arrival above which a "Between" train is assumed to be on a long stretch of track
/// (from traintimes.org.uk's placement rules). Below it, the stretch is assumed to take
/// [`BETWEEN_DEFAULT_LEG_S`].
const BETWEEN_LONG_LEG_S: f64 = 150.0;

/// Assumed travel time between two stations when the train is due within
/// [`BETWEEN_LONG_LEG_S`]: a typical central-London stretch takes two to three minutes.
const BETWEEN_DEFAULT_LEG_S: f64 = 180.0;

/// On a long stretch, how long the train is assumed to have been travelling already.
const BETWEEN_ELAPSED_S: f64 = 30.0;

/// How long ago a train that has "Left X" is assumed to have pulled out. TfL's data moves in
/// 30-second steps, so "left" means at most about that long ago.
const LEFT_ELAPSED_S: f64 = 30.0;

/// How far along the last stretch an "Approaching X" train is drawn: close enough to read as
/// arriving, far enough to stay distinguishable from a train standing at X.
const APPROACHING_PROGRESS: f64 = 0.9;

/// Two groups of the same train id due at the same station within this many seconds are one
/// train reported twice (TfL sometimes has two sources for a train, 30 s apart).
const NEAR_DUPLICATE_WINDOW_S: f64 = 60.0;

/// A group listing the same station twice at least this far apart is two trains sharing an id.
/// Smaller gaps are one train reported twice: at termini TfL lists both platforms, about a
/// minute apart. Two real trains with the same id and destination are many minutes apart.
const TWO_TRAINS_GAP_S: f64 = 180.0;

/// A station a train is due at, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    /// The station.
    pub station: StationId,
    /// When the train is expected there.
    pub eta: Timestamp,
}

/// One train, assembled from all its predictions.
#[derive(Debug, Clone, PartialEq)]
pub struct Train {
    /// The line it runs on: the line most of its predictions were listed under.
    pub line: Line,
    /// TfL's train number (not unique on its own).
    pub vehicle_id: String,
    /// Where it terminates, if TfL says. Falls back to TfL's `towards` text, which can be a
    /// placeholder: use [`crate::display_destination`] to show it.
    pub destination: Option<String>,
    /// Where TfL says it is now.
    pub location: Location,
    /// Ids of the predictions it was built from, for matching trains between polls.
    pub prediction_ids: Vec<String>,
    /// Stations it's due at, soonest first; the first is its next stop.
    pub timeline: Vec<Stop>,
}

impl Train {
    /// Returns the stop the train reaches next at `now`: the first in its timeline not yet
    /// passed (one due exactly at `now` still counts). If every stop has passed, as when data is
    /// stale, it's the last one, which the train is still heading for or standing at. `None` only
    /// for an empty timeline.
    #[must_use]
    pub fn next_stop(&self, now: Timestamp) -> Option<&Stop> {
        self.timeline
            .iter()
            .find(|stop| stop.eta >= now)
            .or_else(|| self.timeline.last())
    }
}

/// A position on the track: `progress` of the way from station `from` to station `to` along
/// `line` (0.0 = at `from`, 1.0 = at `to`).
#[derive(Debug, Clone, PartialEq)]
pub struct TrackPos {
    /// The line whose track this is.
    pub line: Line,
    /// The station behind the train.
    pub from: StationId,
    /// The station ahead of it.
    pub to: StationId,
    /// Fraction of the way from `from` to `to`, by distance.
    pub progress: f64,
}

/// How far a "Between A and B" train is from A to B, given it's due at B in `tts` seconds.
#[must_use]
pub fn progress_between(tts: f64) -> f64 {
    let tts = tts.max(0.0);
    let leg = if tts > BETWEEN_LONG_LEG_S {
        tts + BETWEEN_ELAPSED_S
    } else {
        BETWEEN_DEFAULT_LEG_S
    };
    ((leg - tts) / leg).clamp(0.0, 1.0)
}

/// How far a train that has "Left A" is towards its next stop, due in `tts` seconds.
#[must_use]
pub fn progress_after_leaving(tts: f64) -> f64 {
    LEFT_ELAPSED_S / (tts.max(0.0) + LEFT_ELAPSED_S)
}

/// One prediction after duplicates across lines are merged, with the lines it was listed under.
struct Record<'a> {
    prediction: &'a Prediction,
    lines: Vec<Line>,
}

/// Groups predictions into trains (see the design's "Grouping" rules).
///
/// 1. Identical predictions listed under two lines count once.
/// 2. Predictions group by train id and destination (as traintimes.org.uk does). A train's later
///    stops often carry older location text, so location text doesn't split a group, except:
///    - the dummy ids ("000", blank) group by location too, since they cover many trains;
///    - a group that lists the same station twice, more than a minute apart, is two trains
///      sharing an id, and splits by location.
/// 3. Two groups with the same id due at the same station within a minute merge.
/// 4. Each train keeps its earliest prediction per station; its line is the one most of its
///    predictions were listed under, and its location is its next stop's location text.
///
/// Predictions for lines this app doesn't know are skipped.
#[must_use]
pub fn group_trains(predictions: &[Prediction]) -> Vec<Train> {
    let mut records: Vec<Record<'_>> = Vec::new();
    let mut seen: HashMap<(&str, &str, Timestamp), usize> = HashMap::new();
    for prediction in predictions {
        let Some(line) = Line::from_id(&prediction.line_id) else {
            continue;
        };
        let key = (
            prediction.vehicle_id.as_str(),
            prediction.naptan_id.as_str(),
            prediction.expected_arrival,
        );
        if let Some(&i) = seen.get(&key) {
            records[i].lines.push(line);
        } else {
            seen.insert(key, records.len());
            records.push(Record {
                prediction,
                lines: vec![line],
            });
        }
    }

    let mut groups: BTreeMap<(String, String, String), Vec<&Record<'_>>> = BTreeMap::new();
    for record in &records {
        let p = record.prediction;
        // Dummy ids cover many trains, so only for them does location text split the group.
        let location = if is_dummy_id(&p.vehicle_id) {
            location_key(p)
        } else {
            String::new()
        };
        groups
            .entry((p.vehicle_id.clone(), destination_key(p), location))
            .or_default()
            .push(record);
    }

    let mut trains: Vec<Train> = Vec::new();
    for ((vehicle_id, _, _), members) in groups {
        if lists_a_station_twice(&members) {
            let mut by_location: BTreeMap<String, Vec<&Record<'_>>> = BTreeMap::new();
            for record in members {
                by_location
                    .entry(location_key(record.prediction))
                    .or_default()
                    .push(record);
            }
            trains.extend(
                by_location
                    .into_values()
                    .map(|m| build_train(vehicle_id.clone(), m)),
            );
        } else {
            trains.push(build_train(vehicle_id, members));
        }
    }
    merge_near_duplicates(&mut trains);
    trains.sort_by(|a, b| {
        (a.line, &a.vehicle_id, a.timeline[0].eta).cmp(&(b.line, &b.vehicle_id, b.timeline[0].eta))
    });
    trains
}

fn build_train(vehicle_id: String, mut members: Vec<&Record<'_>>) -> Train {
    members.sort_by_key(|r| r.prediction.expected_arrival);
    let mut votes: BTreeMap<Line, usize> = BTreeMap::new();
    let mut timeline: Vec<Stop> = Vec::new();
    let mut prediction_ids = Vec::new();
    for record in &members {
        for line in &record.lines {
            *votes.entry(*line).or_default() += 1;
        }
        let p = record.prediction;
        prediction_ids.push(p.id.clone());
        if !timeline.iter().any(|s| s.station.as_str() == p.naptan_id) {
            timeline.push(Stop {
                station: StationId::new(&p.naptan_id),
                eta: p.expected_arrival,
            });
        }
    }
    // Most votes wins; ties go to the line that sorts first, so the result is deterministic.
    let line = votes
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(line, _)| *line)
        .expect("a group always has at least one prediction");
    let first = members[0].prediction;
    Train {
        line,
        vehicle_id,
        destination: first
            .destination_name
            .as_deref()
            .map(|d| everyday_name(d).to_owned())
            .or_else(|| first.towards.clone()),
        // The next stop's record has the freshest idea of where the train is.
        location: parse_location(&location_key(first)),
        prediction_ids,
        timeline,
    }
}

/// Merges trains with the same id whose next stop is the same station within
/// [`NEAR_DUPLICATE_WINDOW_S`]. The train with more stops survives; on a tie, the one due sooner.
fn merge_near_duplicates(trains: &mut Vec<Train>) {
    trains.sort_by(|a, b| {
        (&a.vehicle_id, b.timeline.len(), a.timeline[0].eta).cmp(&(
            &b.vehicle_id,
            a.timeline.len(),
            b.timeline[0].eta,
        ))
    });
    let mut kept: Vec<Train> = Vec::with_capacity(trains.len());
    for train in trains.drain(..) {
        let duplicate_of = kept.iter_mut().find(|k| {
            k.vehicle_id == train.vehicle_id
                && k.timeline[0].station == train.timeline[0].station
                && k.timeline[0]
                    .eta
                    .duration_since(train.timeline[0].eta)
                    .as_secs_f64()
                    .abs()
                    <= NEAR_DUPLICATE_WINDOW_S
        });
        match duplicate_of {
            Some(survivor) => survivor.prediction_ids.extend(train.prediction_ids),
            None => kept.push(train),
        }
    }
    *trains = kept;
}

/// TfL's placeholder train ids: "000" (and blank) stand for many unrelated trains.
fn is_dummy_id(vehicle_id: &str) -> bool {
    vehicle_id.is_empty() || vehicle_id.chars().all(|c| c == '0')
}

/// A record's location text, normalised so all records of one train at one moment agree.
fn location_key(p: &Prediction) -> String {
    normalise_location(&p.current_location, everyday_name(&p.station_name))
}

/// True if the group lists one station twice at least [`TWO_TRAINS_GAP_S`] apart: one train
/// can't be due at the same station twice within its next half hour, so it's two trains.
fn lists_a_station_twice(members: &[&Record<'_>]) -> bool {
    let mut first_eta: HashMap<&str, Timestamp> = HashMap::new();
    members.iter().any(|record| {
        let p = record.prediction;
        match first_eta.insert(p.naptan_id.as_str(), p.expected_arrival) {
            Some(other) => {
                p.expected_arrival.duration_since(other).as_secs_f64().abs() >= TWO_TRAINS_GAP_S
            }
            None => false,
        }
    })
}

/// The destination part of a train's grouping key: whatever TfL gives, in order of reliability.
fn destination_key(p: &Prediction) -> String {
    p.destination_naptan_id
        .clone()
        .or_else(|| p.destination_name.clone())
        .or_else(|| p.towards.clone())
        .unwrap_or_default()
}

/// Drops TfL's " Underground Station" suffix.
fn everyday_name(name: &str) -> &str {
    name.strip_suffix(" Underground Station").unwrap_or(name)
}

/// Estimates where `train` is at `now` (see the design's "Placing a train" rules).
///
/// Returns `None` for trains in sidings, or whose next stop isn't on the network.
#[must_use]
pub fn place(
    train: &Train,
    network: &Network,
    names: &NameIndex,
    now: Timestamp,
) -> Option<TrackPos> {
    let next = train.timeline.first()?;
    let s1 = &next.station;
    network.station(s1)?;
    let s2 = train.timeline.get(1).map(|stop| &stop.station);
    let tts = next.eta.duration_since(now).as_secs_f64().max(0.0);
    let resolve = |name: &str| names.resolve(name, train.line);

    let placed = match &train.location {
        Location::Siding => return None,
        Location::AtPlatform => at_station(network, train.line, s1, s2),
        Location::At(name) => match resolve(name) {
            Some(x) if &x == s1 => at_station(network, train.line, s1, s2),
            Some(x) => on_edge(network, train.line, &x, s1, 0.0),
            None => None,
        },
        Location::Between(a, b) => match (resolve(a), resolve(b)) {
            (Some(a), Some(b)) => on_edge(network, train.line, &a, &b, progress_between(tts)),
            _ => None,
        },
        Location::Left(a) => resolve(a)
            .and_then(|a| on_edge(network, train.line, &a, s1, progress_after_leaving(tts))),
        Location::Approaching(x) => resolve(x).filter(|x| x == s1).and_then(|_| {
            previous_station(network, train.line, s1, s2).map(|(line, from)| TrackPos {
                line,
                from,
                to: s1.clone(),
                progress: APPROACHING_PROGRESS.max(progress_between(tts)),
            })
        }),
        Location::Unknown => None,
    };
    // Whatever the text said, if it didn't give a usable place, place the train by time alone
    // on the stretch into its next stop.
    placed.or_else(|| by_time(network, train.line, s1, s2, tts))
}

/// On the stretch into `s1`, `progress_between(tts)` of the way along.
fn by_time(
    network: &Network,
    line: Line,
    s1: &StationId,
    s2: Option<&StationId>,
    tts: f64,
) -> Option<TrackPos> {
    match previous_station(network, line, s1, s2) {
        Some((line, from)) => Some(TrackPos {
            line,
            from,
            to: s1.clone(),
            progress: progress_between(tts),
        }),
        None => at_station(network, line, s1, s2),
    }
}

/// Standing at `s1`: the end of the stretch into it, or the start of the stretch out of it when
/// `s1` is where the train starts.
fn at_station(
    network: &Network,
    line: Line,
    s1: &StationId,
    s2: Option<&StationId>,
) -> Option<TrackPos> {
    if let Some((line, from)) = previous_station(network, line, s1, s2) {
        return Some(TrackPos {
            line,
            from,
            to: s1.clone(),
            progress: 1.0,
        });
    }
    let s2 = s2?;
    on_edge(network, line, s1, s2, 0.0)
}

/// A position between adjacent stations `a` and `b`, preferring `line` but accepting any line
/// joining them (TfL sometimes lists a train under the wrong sub-surface line).
fn on_edge(
    network: &Network,
    line: Line,
    a: &StationId,
    b: &StationId,
    progress: f64,
) -> Option<TrackPos> {
    edge_line(network, line, a, b).map(|line| TrackPos {
        line,
        from: a.clone(),
        to: b.clone(),
        progress,
    })
}

/// The line joining adjacent stations `a` and `b`: `preferred` if it does, else any line that does.
fn edge_line(network: &Network, preferred: Line, a: &StationId, b: &StationId) -> Option<Line> {
    let others = network.station(a).map_or_default(|s| s.lines.clone());
    std::iter::once(preferred)
        .chain(others)
        .find(|line| network.neighbours(*line, a).contains(b))
}

/// The station a train reaches `s1` from: a neighbour of `s1` that isn't where it goes next.
fn previous_station(
    network: &Network,
    line: Line,
    s1: &StationId,
    s2: Option<&StationId>,
) -> Option<(Line, StationId)> {
    let others = network.station(s1).map_or_default(|s| s.lines.clone());
    std::iter::once(line).chain(others).find_map(|line| {
        network
            .neighbours(line, s1)
            .iter()
            .find(|n| Some(*n) != s2)
            .map(|n| (line, n.clone()))
    })
}
