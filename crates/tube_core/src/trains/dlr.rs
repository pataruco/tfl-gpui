//! DLR trains, rebuilt from their predictions' times.
//!
//! TfL sends no train number and no location text for the DLR, and a DLR prediction's `id`
//! names the station, not the train: every prediction at one station has the same id, poll
//! after poll. So the predictions can't be grouped by train the way the other lines' are.
//! Instead, for each destination:
//!
//! 1. The way trains run towards it is found first ([`Route`]): from each station that has a
//!    TfL service to the destination, the one next station a train goes on to. It keeps to the
//!    directions trains run ([`DLR_ONE_WAY`]) and the ways they take through junctions
//!    ([`DLR_NO_THROUGH`]), so it branches out from the destination like a tree. A station
//!    where two branches meet (a junction such as Canning Town towards Woolwich Arsenal) has
//!    two stations before it.
//! 2. Each station keeps its predictions for that destination, soonest first. The stations are
//!    taken furthest from the destination first, and each one's predictions are joined to the
//!    trains coming from the stations before it. Trains don't overtake, so on one stretch the
//!    order of arrival times at a station is the order of the trains.
//!    - With one station before it (or none), each train coming in takes the soonest
//!      prediction at least [`MIN_LEG_S`] after its last stop and no more than [`MAX_LEG_S`]
//!      after it. The soonest prediction is a train of its own, between the two stations, when
//!      it's due sooner than the soonest train due at the station before it could get there:
//!      at least [`MIN_LEG_S`] after that one is due there. A station with no prediction at the
//!      station before it starts a train too: trains set out from there.
//!    - Where branches meet, a train coming in on either branch could take any prediction, so
//!      each takes the one nearest to [`TYPICAL_LEG_S`] after its last stop, best fits first.
//!      A prediction left over is a train of its own, between the junction and a station before
//!      it, if it's due sooner than the soonest train at that station would get there
//!      ([`TYPICAL_LEG_S`] after it), or that station has no prediction: at most one per
//!      branch.
//! 3. A train ends where no prediction is left for it.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, VecDeque};

use jiff::{SignedDuration, Timestamp};

use super::{Record, Stop, Train, build_train, location_key};
use crate::network::everyday_name;
use crate::{Line, Network, StationId, parse_location};

/// The DLR's stretches of track that trains run on one way only, `(from, to)`: the two sides of
/// the Delta junction's triangle by Westferry, West India Quay and Canary Wharf.
///
/// Trains from Bank to Lewisham run from Westferry straight to Canary Wharf, under the
/// junction; trains the other way call at West India Quay before Westferry. Every other DLR
/// stretch is run both ways. Without this, Canary Wharf would look as near to Bank as West India
/// Quay, and the trains between them would be lost.
pub const DLR_ONE_WAY: [(&str, &str); 2] = [
    ("940GZZDLWFE", "940GZZDLCAN"),
    ("940GZZDLWIQ", "940GZZDLWFE"),
];

/// The ways through DLR junctions that no train takes, `(from, via, to)`: a train coming from
/// `from` to `via` never goes on to `to`.
///
/// They are the turns at junctions that no TfL route sequence makes, either way round, leaving
/// out those [`DLR_ONE_WAY`] already rules out. Without them a station can look as near a
/// destination along two ways, one of which no train runs. Towards Lewisham, Poplar → Westferry
/// → Canary Wharf is as short as Poplar → West India Quay → Canary Wharf, but only the second is
/// run. Stratford's and Canning Town's loops of track give more such ties.
pub const DLR_NO_THROUGH: [(&str, &str, &str); 25] = [
    ("940GZZDLALL", "940GZZDLPOP", "940GZZDLBLA"),
    ("940GZZDLALL", "940GZZDLPOP", "940GZZDLWFE"),
    ("940GZZDLBLA", "940GZZDLPOP", "940GZZDLALL"),
    ("940GZZDLBLA", "940GZZDLPOP", "940GZZDLWIQ"),
    ("940GZZDLBNK", "940GZZDLSHA", "940GZZDLTWG"),
    ("940GZZDLEIN", "940GZZDLCGT", "940GZZDLSTL"),
    ("940GZZDLPOP", "940GZZDLWFE", "940GZZDLCAN"),
    ("940GZZDLPOP", "940GZZDLWIQ", "940GZZDLWFE"),
    ("940GZZDLPUD", "940GZZDLSTD", "940GZZDLSHS"),
    ("940GZZDLPUD", "940GZZDLSTD", "940GZZDLSIT"),
    ("940GZZDLRVC", "940GZZDLCGT", "940GZZDLSTL"),
    ("940GZZDLRVC", "940GZZDLCGT", "940GZZDLWSV"),
    ("940GZZDLSHS", "940GZZDLSTD", "940GZZDLPUD"),
    ("940GZZDLSIT", "940GZZDLSTD", "940GZZDLPUD"),
    ("940GZZDLSTL", "940GZZDLCGT", "940GZZDLEIN"),
    ("940GZZDLSTL", "940GZZDLCGT", "940GZZDLRVC"),
    ("940GZZDLTWG", "940GZZDLSHA", "940GZZDLBNK"),
    ("940GZZDLWFE", "940GZZDLCAN", "940GZZDLWIQ"),
    ("940GZZDLWFE", "940GZZDLPOP", "940GZZDLALL"),
    ("940GZZDLWFE", "940GZZDLPOP", "940GZZDLWIQ"),
    ("940GZZDLWIQ", "940GZZDLPOP", "940GZZDLBLA"),
    ("940GZZDLWIQ", "940GZZDLPOP", "940GZZDLWFE"),
    ("940GZZDLWIQ", "940GZZDLWFE", "940GZZDLCAN"),
    ("940GZZDLWIQ", "940GZZDLWFE", "940GZZDLPOP"),
    ("940GZZDLWSV", "940GZZDLCGT", "940GZZDLRVC"),
];

/// The shortest time, in seconds, a DLR train takes from one station to the next.
///
/// DLR predictions come in whole minutes (to within a second or two), and the shortest
/// stretches take about one, so two predictions less than half a minute apart at neighbouring
/// stations can't be the same train.
const MIN_LEG_S: i64 = 30;

/// The longest time, in seconds, a DLR train is taken to need from one station to the next.
///
/// The longest stretches take about four minutes, junction waits included. A timeline ends
/// before a longer gap: the next prediction there is a later train's.
const MAX_LEG_S: f64 = 300.0;

/// How long, in seconds, a DLR train takes from one station to the next, as a rule.
///
/// Most stretches take one or two minutes in TfL's predictions. Where two branches meet, a
/// train coming in takes the prediction nearest this long after its last stop.
const TYPICAL_LEG_S: i64 = 120;

/// How far, in seconds, a DLR train's arrival time at a station may move between two polls for
/// it still to be recognised as the same train ([`match_keys`]).
const MATCH_WINDOW_S: i64 = 60;

/// Builds the DLR trains from `records`, all of them DLR predictions inside the horizon.
///
/// Each train gets a made-up id, `dlr:<destination id>:<station id>`, naming where it terminates
/// and the first stop of its timeline; a second train starting at the same station (where
/// branches meet) gets `:2` after it. The id doesn't last from one poll to the next, and TfL's
/// prediction ids name stations, so a train's `prediction_ids` are [`match_keys`] instead.
///
/// Predictions whose destination isn't a DLR station of `network` can't be ordered along the
/// line, so each such destination becomes one train, as for other lines.
pub(super) fn dlr_trains(records: &[&Record<'_>], network: &Network) -> Vec<Train> {
    let mut by_destination: BTreeMap<&str, Vec<&Record<'_>>> = BTreeMap::new();
    for record in records {
        by_destination
            .entry(record.destination.as_str())
            .or_default()
            .push(record);
    }
    let mut trains = Vec::new();
    for (destination, members) in by_destination {
        let terminus = StationId::new(destination);
        if network
            .station(&terminus)
            .is_some_and(|s| s.lines.contains(&Line::Dlr))
        {
            trains.extend(towards(&terminus, &members, network));
        } else {
            let mut train = build_train(format!("dlr:{destination}"), members);
            train.prediction_ids = match_keys(destination, &train.timeline);
            trains.push(train);
        }
    }
    trains
}

/// The trains heading for `terminus`, built from `members`, its predictions.
fn towards(terminus: &StationId, members: &[&Record<'_>], network: &Network) -> Vec<Train> {
    let route = Route::to(terminus, network);
    // Each station's predictions, soonest first. A station with no service to the terminus
    // can't be ordered, so its predictions are left out.
    let mut at: HashMap<&StationId, Vec<&Record<'_>>> = HashMap::new();
    for record in members {
        if route.hops.contains_key(&record.station) {
            at.entry(&record.station).or_default().push(record);
        }
    }
    let min_leg = SignedDuration::from_secs(MIN_LEG_S);
    for list in at.values_mut() {
        list.sort_by_key(|r| r.prediction.expected_arrival);
        // TfL lists some trains twice, a second or two apart, once for each of two platforms
        // (Canary Wharf towards Lewisham). Two trains to one place can't be due at one
        // station so close together, so the later of the two is dropped.
        list.dedup_by(|later, kept| {
            later.prediction.expected_arrival < kept.prediction.expected_arrival + min_leg
        });
    }
    let soonest = |id: &StationId| at.get(id).map(|list| list[0].prediction.expected_arrival);

    // Furthest from the terminus first: the stations before each one come before it.
    let mut order: Vec<&StationId> = at.keys().copied().collect();
    order.sort_by_key(|&s| (Reverse(route.hops[s]), s));

    // Each train's stops so far, and the trains whose last stop so far is each station.
    let mut chains: Vec<Vec<&Record<'_>>> = Vec::new();
    let mut ends: HashMap<&StationId, Vec<usize>> = HashMap::new();
    for s in order {
        let list = &at[s];
        let before = route.before(s);
        // The trains coming in from each station before `s`, soonest last stop first.
        let arriving: Vec<Vec<Arriving>> = before
            .iter()
            .map(|p| {
                let mut trains: Vec<Arriving> = ends
                    .remove(p)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| {
                        (
                            c,
                            chains[c][chains[c].len() - 1].prediction.expected_arrival,
                        )
                    })
                    .collect();
                trains.sort_by_key(|&(c, eta)| (eta, c));
                trains
            })
            .collect();
        let soonest_before: Vec<Option<Timestamp>> = before.iter().map(|p| soonest(p)).collect();
        let times: Vec<Timestamp> = list.iter().map(|r| r.prediction.expected_arrival).collect();
        let (links, heads) = if before.len() > 1 {
            join(&times, &arriving, &soonest_before)
        } else {
            follow(
                &times,
                arriving.first().map_or(&[], Vec::as_slice),
                soonest_before.first().copied().flatten(),
            )
        };
        let mut here = Vec::with_capacity(links.len() + heads.len());
        for (c, i) in links {
            chains[c].push(list[i]);
            here.push(c);
        }
        for i in heads {
            here.push(chains.len());
            chains.push(vec![list[i]]);
        }
        ends.insert(s, here);
    }

    let mut starts: HashMap<&StationId, usize> = HashMap::new();
    chains
        .iter()
        .map(|chain| {
            let n = starts.entry(&chain[0].station).or_default();
            *n += 1;
            train(terminus, chain, *n)
        })
        .collect()
}

/// A train coming in to a station: its place in the list of trains, and when it's due at its
/// last stop so far.
type Arriving = (usize, Timestamp);

/// Joins the trains `arriving` from the one station before a station (if any) to `times`, that
/// station's arrival times, soonest first. `soonest` is the soonest train due at the station
/// before.
///
/// Returns which train takes which time, `(train, place in times)`, and the places of the times
/// that start trains of their own.
fn follow(
    times: &[Timestamp],
    arriving: &[Arriving],
    soonest: Option<Timestamp>,
) -> (Vec<(usize, usize)>, Vec<usize>) {
    let min_leg = SignedDuration::from_secs(MIN_LEG_S);
    let mut taken = vec![false; times.len()];
    let mut links = Vec::new();
    for &(c, eta) in arriving {
        let Some(i) = (0..times.len()).find(|&i| !taken[i] && times[i] >= eta + min_leg) else {
            continue;
        };
        if times[i].duration_since(eta).as_secs_f64() <= MAX_LEG_S {
            taken[i] = true;
            links.push((c, i));
        }
    }
    let head = !taken[0] && soonest.is_none_or(|t| times[0] < t + min_leg);
    (links, if head { vec![0] } else { Vec::new() })
}

/// Joins the trains `arriving` from each of the stations before a junction to `times`, the
/// junction's arrival times, soonest first. `soonest` holds the soonest train due at each
/// station before.
///
/// Returns which train takes which time, `(train, place in times)`, and the places of the times
/// that start trains of their own.
fn join(
    times: &[Timestamp],
    arriving: &[Vec<Arriving>],
    soonest: &[Option<Timestamp>],
) -> (Vec<(usize, usize)>, Vec<usize>) {
    let min_leg = SignedDuration::from_secs(MIN_LEG_S);
    let typical = SignedDuration::from_secs(TYPICAL_LEG_S);
    // Every time each train could take: (how far from a typical leg, branch, train, time).
    let mut fits: Vec<(i64, usize, usize, usize)> = Vec::new();
    for (b, trains) in arriving.iter().enumerate() {
        for (k, &(_, eta)) in trains.iter().enumerate() {
            for (i, &t) in times.iter().enumerate() {
                if t >= eta + min_leg && t.duration_since(eta).as_secs_f64() <= MAX_LEG_S {
                    let off = t.duration_since(eta + typical).as_secs().abs();
                    fits.push((off, b, k, i));
                }
            }
        }
    }
    fits.sort_unstable();
    let mut taken = vec![false; times.len()];
    // For each branch, the time each of its trains took.
    let mut took: Vec<Vec<Option<usize>>> = arriving.iter().map(|t| vec![None; t.len()]).collect();
    for (_, b, k, i) in fits {
        if taken[i] || took[b][k].is_some() {
            continue;
        }
        // Trains on one branch keep their order.
        let overtakes = took[b]
            .iter()
            .enumerate()
            .any(|(k2, t2)| t2.is_some_and(|i2| (k2 < k) != (i2 < i)));
        if !overtakes {
            taken[i] = true;
            took[b][k] = Some(i);
        }
    }
    let links = took
        .iter()
        .zip(arriving)
        .flat_map(|(took, trains)| {
            took.iter()
                .zip(trains)
                .filter_map(|(i, &(c, _))| i.map(|i| (c, i)))
        })
        .collect();

    // A time no train took is a train between the junction and a station before it, if it's
    // due before the soonest train at that station would get there, one per branch, tightest
    // branch first. A station before with no prediction gives one only if the junction's
    // soonest time is left: that branch may have no trains at all.
    let mut limits: Vec<Option<Timestamp>> =
        soonest.iter().map(|s| s.map(|t| t + typical)).collect();
    limits.sort_by_key(|l| (l.is_none(), *l));
    let mut heads = Vec::new();
    for limit in limits {
        let free = (0..times.len())
            .find(|&i| !taken[i] && !heads.contains(&i) && limit.map_or(i == 0, |l| times[i] < l));
        heads.extend(free);
    }
    heads.sort_unstable();
    (links, heads)
}

/// How DLR trains run towards one destination: from each station that has a service there,
/// how many stops it is and which station a train goes on to next.
#[derive(Debug)]
struct Route {
    /// How many stops each station is from the destination (0 for the destination itself).
    hops: HashMap<StationId, usize>,
    /// The station a train goes on to from each station but the destination.
    next: HashMap<StationId, StationId>,
}

impl Route {
    /// Finds the way trains run to `terminus`.
    ///
    /// It searches back from `terminus` one stretch of track at a time, along the directions
    /// trains run ([`DLR_ONE_WAY`]) and the ways through junctions they take
    /// ([`DLR_NO_THROUGH`]). Each station goes on along its shortest way there. On the DLR no
    /// station has two shortest ways to any station (checked in the tests); were there a tie,
    /// the next station with the lower id would win.
    fn to(terminus: &StationId, network: &Network) -> Self {
        let mut best: HashMap<StationId, (usize, StationId)> = HashMap::new();
        for ((x, y), d) in stretches(terminus, network) {
            match best.entry(x) {
                Entry::Vacant(e) => {
                    e.insert((d, y));
                }
                Entry::Occupied(mut e) => {
                    if (d, &y) < (e.get().0, &e.get().1) {
                        e.insert((d, y));
                    }
                }
            }
        }
        let mut hops = HashMap::from([(terminus.clone(), 0)]);
        let mut next = HashMap::new();
        for (x, (d, y)) in best {
            hops.insert(x.clone(), d);
            next.insert(x, y);
        }
        Self { hops, next }
    }

    /// The stations trains come to `id` from, in id order.
    fn before(&self, id: &StationId) -> Vec<&StationId> {
        let mut before: Vec<&StationId> = self
            .next
            .iter()
            .filter(|&(_, n)| n == id)
            .map(|(p, _)| p)
            .collect();
        before.sort_unstable();
        before
    }
}

/// How many stops it is to `terminus` from a DLR station `x` setting off to its neighbour `y`,
/// for each `(x, y)` a train runs along on its way there ([`Route::to`]).
fn stretches(terminus: &StationId, network: &Network) -> HashMap<(StationId, StationId), usize> {
    let mut stretches: HashMap<(StationId, StationId), usize> = HashMap::new();
    let mut queue = VecDeque::new();
    for n in network.neighbours(Line::Dlr, terminus) {
        if runs(n, terminus) {
            stretches.insert((n.clone(), terminus.clone()), 1);
            queue.push_back((n.clone(), terminus.clone()));
        }
    }
    while let Some((y, z)) = queue.pop_front() {
        let d = stretches[&(y.clone(), z.clone())];
        for x in network.neighbours(Line::Dlr, &y) {
            if *x == z || x == terminus || !runs(x, &y) || !through(x, &y, &z) {
                continue;
            }
            if let Entry::Vacant(e) = stretches.entry((x.clone(), y.clone())) {
                e.insert(d + 1);
                queue.push_back((x.clone(), y.clone()));
            }
        }
    }
    stretches
}

/// Whether DLR trains run from station `a` to its neighbour `b` ([`DLR_ONE_WAY`]).
fn runs(a: &StationId, b: &StationId) -> bool {
    !DLR_ONE_WAY
        .iter()
        .any(|&(from, to)| (to, from) == (a.as_str(), b.as_str()))
}

/// Whether a DLR train coming from `a` to `b` may go on to `c` ([`DLR_NO_THROUGH`]).
fn through(a: &StationId, b: &StationId, c: &StationId) -> bool {
    !DLR_NO_THROUGH.contains(&(a.as_str(), b.as_str(), c.as_str()))
}

/// The train heading for `terminus` whose stops are `chain`: the `n`th to start at its first
/// stop.
fn train(terminus: &StationId, chain: &[&Record<'_>], n: usize) -> Train {
    let first = chain[0].prediction;
    let head = &chain[0].station;
    let timeline: Vec<Stop> = chain
        .iter()
        .map(|r| Stop {
            station: r.station.clone(),
            eta: r.prediction.expected_arrival,
        })
        .collect();
    let vehicle_id = if n == 1 {
        format!("dlr:{terminus}:{head}")
    } else {
        format!("dlr:{terminus}:{head}:{n}")
    };
    Train {
        line: Line::Dlr,
        vehicle_id,
        destination: first
            .destination_name
            .as_deref()
            .map(|d| everyday_name(d).to_owned())
            .or_else(|| first.towards.clone()),
        location: parse_location(&location_key(first)),
        prediction_ids: match_keys(terminus.as_str(), &timeline),
        timeline,
    }
}

/// Stand-ins for prediction ids for a DLR train heading for `destination` with `timeline`, so
/// that [`crate::match_trains`] can find it again in the next poll.
///
/// Each stop gives two keys, `dlr:<destination>:<station>:<n>`: `n` is the number of the
/// [`MATCH_WINDOW_S`]-long window its arrival time falls in, and the next number. Two arrival
/// times at a station less than [`MATCH_WINDOW_S`] apart always share a key; twice that or more
/// apart, never. Trains to one destination are minutes apart, so a shared key is the same train.
fn match_keys(destination: &str, timeline: &[Stop]) -> Vec<String> {
    timeline
        .iter()
        .flat_map(|stop| {
            let n = stop.eta.as_second().div_euclid(MATCH_WINDOW_S);
            [n, n + 1].map(|w| format!("dlr:{destination}:{}:{w}", stop.station))
        })
        .collect()
}

#[cfg(test)]
mod tests;
