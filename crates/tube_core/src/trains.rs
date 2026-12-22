//! Turns TfL arrival predictions into trains and estimates where each one is.
//!
//! TfL publishes predictions, not positions: every train appears once per station it's heading
//! for. [`group_trains`] works out which predictions belong to the same train, and [`place`]
//! puts each train on the track using its `currentLocation` text and how soon it's due.
//!
//! The Elizabeth line and the Overground differ from the Tube in three ways, handled while
//! grouping: their location text is always blank (so they're placed by time alone), they
//! predict up to two hours ahead (so far predictions are dropped), and a train's predictions
//! can run on into its next trip (so its timeline ends at the first long gap).
//!
//! The DLR has all three, and no train numbers either: its trains are rebuilt from the times
//! of its predictions along the line (see the `dlr` module).

mod dlr;

pub use dlr::{DLR_NO_THROUGH, DLR_ONE_WAY};

use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;

use crate::location::normalise_location;
use crate::network::everyday_name;
use crate::track::distance_m;
use crate::{Line, Location, Mode, NameIndex, Network, Prediction, StationId, parse_location};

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

/// How far ahead, in seconds, a DLR, Elizabeth line or Overground prediction may be and still
/// count.
///
/// These lines predict up to two hours ahead; a train whose next stop is further off than this
/// hasn't set out yet, and would only sit parked short of that stop. The Tube's own predictions
/// end at about this horizon, so it keeps them all.
pub const RAIL_HORIZON_S: i64 = 1800;

/// The longest gap, in seconds, between consecutive stops of an Elizabeth line or Overground
/// train.
///
/// After a longer gap the same train is on its next trip (an Elizabeth line train due in 10 s
/// and next in 88 min), so its timeline ends there. DLR trains end at a much shorter gap of
/// their own between neighbouring stations (see the `dlr` module); only DLR predictions to a
/// destination off the DLR, grouped as one train, end at this one.
pub const TRIP_GAP_S: f64 = 900.0;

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
    /// TfL's train number (not unique on its own). The DLR has none, so its trains get a
    /// made-up one, `dlr:<destination id>:<first stop id>`, unique in one poll only.
    pub vehicle_id: String,
    /// Where it terminates, if TfL says. Falls back to TfL's `towards` text, which can be a
    /// placeholder: use [`crate::display_destination`] to show it.
    pub destination: Option<String>,
    /// Where TfL says it is now.
    pub location: Location,
    /// Ids of the predictions it was built from, for matching trains between polls.
    ///
    /// A DLR prediction's id names its station, not its train, so a DLR train has keys made of
    /// its destination, stops and arrival times instead, which the same train shares from one
    /// poll to the next.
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
    /// The network station the prediction is for ([`station_of`]).
    station: StationId,
    /// The lines in `lines` that stop at the prediction's own id, not only at a station it is
    /// read as ([`Network::resolve`]). They win a tied line vote.
    own_lines: Vec<Line>,
    /// The grouping key for where the train terminates ([`destination_key`]).
    destination: String,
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
///    predictions were listed under (on a tie, the one with more of them at its own station
///    ids), and its location is its next stop's location text.
///
/// Station ids are read as `network` knows them ([`Network::resolve`]): the Elizabeth line's
/// predictions at the Overground's Whitechapel id count at its own Whitechapel, and the
/// Lioness's at Kenton count at the station it shares with the Bakerloo. Elizabeth line
/// predictions at platform A or B of Paddington's or Liverpool Street's main-line id count at the
/// core station ([`Network::core_platform`]), where TfL lists the same train too. An id
/// `network` doesn't place on the line stays as it is.
///
/// DLR, Elizabeth line and Overground predictions more than [`RAIL_HORIZON_S`] ahead are dropped
/// first. Elizabeth line and Overground trains' stops end at the first gap longer than
/// [`TRIP_GAP_S`]. The Tube's predictions are all kept.
///
/// DLR predictions carry no train number, so the grouping steps above don't apply to them.
/// Their trains are rebuilt per destination from the order of their arrival times along the
/// line, end at the first gap of more than five minutes between neighbouring stations, and get
/// made-up ids of the form `dlr:<destination id>:<first stop id>` (see the `dlr` module).
///
/// Predictions for lines this app doesn't know are skipped.
#[must_use]
pub fn group_trains(predictions: &[Prediction], network: &Network) -> Vec<Train> {
    let mut records: Vec<Record<'_>> = Vec::new();
    let mut seen: HashMap<(&str, &str, Timestamp, &str), usize> = HashMap::new();
    for prediction in predictions {
        let Some(line) = Line::from_id(&prediction.line_id) else {
            continue;
        };
        if beyond_horizon(prediction, line) {
            continue;
        }
        // DLR predictions all have a blank train number: two trains due at one station at once
        // are told apart by where they're going.
        let towards = match line {
            Line::Dlr => prediction.destination_naptan_id.as_deref().unwrap_or(""),
            _ => "",
        };
        let key = (
            prediction.vehicle_id.as_str(),
            prediction.naptan_id.as_str(),
            prediction.expected_arrival,
            towards,
        );
        let own = network
            .station(&StationId::new(prediction.naptan_id.as_str()))
            .is_some_and(|s| s.lines.contains(&line));
        let i = *seen.entry(key).or_insert_with(|| {
            records.push(Record {
                prediction,
                lines: Vec::new(),
                station: station_of(network, line, prediction),
                own_lines: Vec::new(),
                destination: destination_key(network, line, prediction),
            });
            records.len() - 1
        });
        records[i].lines.push(line);
        if own {
            records[i].own_lines.push(line);
        }
    }

    let (dlr, others): (Vec<&Record<'_>>, Vec<&Record<'_>>) =
        records.iter().partition(|r| r.lines.contains(&Line::Dlr));
    let mut groups: BTreeMap<(String, String, String), Vec<&Record<'_>>> = BTreeMap::new();
    for record in others {
        let p = record.prediction;
        // Dummy ids cover many trains, so only for them does location text split the group.
        let location = if is_dummy_id(&p.vehicle_id) {
            location_key(p)
        } else {
            String::new()
        };
        groups
            .entry((p.vehicle_id.clone(), record.destination.clone(), location))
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
    trains.extend(dlr::dlr_trains(&dlr, network));
    trains.sort_by(|a, b| {
        (a.line, &a.vehicle_id, a.timeline[0].eta).cmp(&(b.line, &b.vehicle_id, b.timeline[0].eta))
    });
    trains
}

fn build_train(vehicle_id: String, mut members: Vec<&Record<'_>>) -> Train {
    members.sort_by_key(|r| r.prediction.expected_arrival);
    if is_rail(members[0].lines[0]) {
        end_at_trip_gap(&mut members);
    }
    // Per line: (predictions listed under it, of which at its own station id).
    let mut votes: BTreeMap<Line, (usize, usize)> = BTreeMap::new();
    let mut timeline: Vec<Stop> = Vec::new();
    let mut prediction_ids = Vec::new();
    for record in &members {
        for line in &record.lines {
            votes.entry(*line).or_default().0 += 1;
        }
        for line in &record.own_lines {
            votes.entry(*line).or_default().1 += 1;
        }
        let p = record.prediction;
        prediction_ids.push(p.id.clone());
        if !timeline.iter().any(|s| s.station == record.station) {
            timeline.push(Stop {
                station: record.station.clone(),
                eta: p.expected_arrival,
            });
        }
    }
    // Most votes wins. On a tie, the line with more predictions at its own station ids: TfL
    // lists a Windrush train's Clapham Junction arrival under the Mildmay too, at the Mildmay's
    // other id there. Then the line that sorts first, so the result is deterministic.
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

/// True for the lines whose predictions reach far ahead and run on into a train's next trip:
/// the DLR, the Elizabeth line and the Overground.
fn is_rail(line: Line) -> bool {
    line.mode() != Mode::Tube
}

/// True if `prediction`, listed under `line`, is a DLR, Elizabeth line or Overground prediction
/// more than [`RAIL_HORIZON_S`] ahead.
fn beyond_horizon(prediction: &Prediction, line: Line) -> bool {
    is_rail(line)
        && prediction
            .time_to_station
            .is_some_and(|tts| tts > RAIL_HORIZON_S)
}

/// Drops every member from the first gap longer than [`TRIP_GAP_S`] on; `members` is sorted by
/// time.
fn end_at_trip_gap(members: &mut Vec<&Record<'_>>) {
    let gap = members.windows(2).position(|pair| {
        let (a, b) = (pair[0].prediction, pair[1].prediction);
        b.expected_arrival
            .duration_since(a.expected_arrival)
            .as_secs_f64()
            > TRIP_GAP_S
    });
    if let Some(i) = gap {
        members.truncate(i + 1);
    }
}

/// The id of the network station `prediction`, listed under `line`, is for: the core station
/// for an Elizabeth line core platform listed under a main-line terminus
/// ([`Network::core_platform`]), else [`resolved`].
fn station_of(network: &Network, line: Line, prediction: &Prediction) -> StationId {
    Network::core_platform(&prediction.naptan_id, prediction.platform_name.as_deref())
        .and_then(|core| network.resolve(line, core))
        .map_or_else(
            || resolved(network, line, &prediction.naptan_id),
            |station| station.id.clone(),
        )
}

/// The id of the station of `line` that TfL's `id` means ([`Network::resolve`]), or `id` itself
/// if `network` doesn't place it on `line` (TfL sometimes lists a Tube train under the wrong
/// sub-surface line).
fn resolved(network: &Network, line: Line, id: &str) -> StationId {
    network
        .resolve(line, id)
        .map_or_else(|| StationId::new(id), |station| station.id.clone())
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
        match first_eta.insert(record.station.as_str(), p.expected_arrival) {
            Some(other) => {
                p.expected_arrival.duration_since(other).as_secs_f64().abs() >= TWO_TRAINS_GAP_S
            }
            None => false,
        }
    })
}

/// The destination part of a train's grouping key: whatever TfL gives, in order of reliability.
/// A destination id is read as `network` knows it, so the Windrush's `910GNWCRELL` and
/// `9100NWCRELL1` are one New Cross.
fn destination_key(network: &Network, line: Line, p: &Prediction) -> String {
    p.destination_naptan_id
        .as_deref()
        .map(|id| resolved(network, line, id).as_str().to_owned())
        .or_else(|| p.destination_name.clone())
        .or_else(|| p.towards.clone())
        .unwrap_or_default()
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
///
/// When the next stop `s2` isn't a neighbour (a rail train running fast past some stations, such
/// as an Elizabeth line train from Paddington's core platforms to Ealing Broadway), it's the
/// neighbour farthest from `s2`, so the train isn't drawn coming from the side it's heading to.
fn previous_station(
    network: &Network,
    line: Line,
    s1: &StationId,
    s2: Option<&StationId>,
) -> Option<(Line, StationId)> {
    let others = network.station(s1).map_or_default(|s| s.lines.clone());
    let s2_pos = s2.and_then(|id| network.station(id)).map(|s| s.pos);
    std::iter::once(line).chain(others).find_map(|line| {
        let neighbours = network.neighbours(line, s1);
        let far_from_next = s2_pos.filter(|_| !s2.is_some_and(|s2| neighbours.contains(s2)));
        let from = match far_from_next {
            Some(next) => neighbours.iter().max_by(|a, b| {
                let away = |id: &StationId| {
                    network
                        .station(id)
                        .map_or(f64::INFINITY, |s| distance_m(s.pos, next))
                };
                away(a).total_cmp(&away(b))
            }),
            None => neighbours.iter().find(|n| Some(*n) != s2),
        };
        from.map(|n| (line, n.clone()))
    })
}
