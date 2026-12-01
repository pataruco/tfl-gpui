//! Moves trains smoothly between polls: where a train is at any moment, given where it was placed
//! and when it's due at its next stops.
//!
//! A [`Motion`] glides a train from its placed position into its next stop, arriving at the
//! predicted time, then on through later stops using the *gaps* between arrival times. It stops
//! at the first stop that isn't adjacent to the previous one (a bad grouping costs a pause, not
//! a leap across London), and stays at its last reachable station until fresh data arrives.

use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};

use crate::{Line, Network, StationId, TrackPos, Train};

/// How long a new estimate takes to blend in, so trains slide to it instead of jumping.
pub const EASE: SignedDuration = SignedDuration::from_secs(1);

/// The share of the gap between two stops that dwelling may take at most, so a short gap still
/// leaves time to travel.
const MAX_DWELL_SHARE: f64 = 0.5;

/// One stretch of travel between adjacent stations.
#[derive(Debug, Clone, PartialEq)]
struct Leg {
    line: Line,
    from: StationId,
    to: StationId,
    depart: Timestamp,
    arrive: Timestamp,
}

/// A blend from where the train was shown to the newer estimate.
#[derive(Debug, Clone, PartialEq)]
struct Blend {
    from: TrackPos,
    start: Timestamp,
}

/// Where a train is at any moment until the next poll.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    start: TrackPos,
    start_time: Timestamp,
    /// When the train reaches `start.to`, if known.
    first_arrival: Option<Timestamp>,
    legs: Vec<Leg>,
    /// The train never goes behind this point on the same stretch.
    floor: Option<TrackPos>,
    blend: Option<Blend>,
}

impl Motion {
    /// Plans a train's movement from `start` (placed at `at`) through its timeline, dwelling up
    /// to `dwell_s` seconds at each station.
    #[must_use]
    pub fn new(
        start: TrackPos,
        at: Timestamp,
        train: &Train,
        network: &Network,
        dwell_s: f64,
    ) -> Self {
        let index = train
            .timeline
            .iter()
            .position(|stop| stop.station == start.to);
        let first_arrival = index.map(|i| train.timeline[i].eta);
        let mut legs = Vec::new();
        if let (Some(i), Some(mut arrived)) = (index, first_arrival) {
            for pair in train.timeline[i..].windows(2) {
                let (from, to) = (&pair[0].station, &pair[1].station);
                let Some(line) = joining_line(network, start.line, from, to) else {
                    break; // Not adjacent: wait at `from` for fresh data.
                };
                let gap = to_secs(pair[1].eta.duration_since(arrived)).max(0.0);
                let dwell = dwell_s.min(gap * MAX_DWELL_SHARE);
                let depart = arrived + SignedDuration::from_secs_f64(dwell);
                let arrive = pair[1].eta.max(depart);
                legs.push(Leg {
                    line,
                    from: from.clone(),
                    to: to.clone(),
                    depart,
                    arrive,
                });
                arrived = arrive;
            }
        }
        Self {
            start,
            start_time: at,
            first_arrival,
            legs,
            floor: None,
            blend: None,
        }
    }

    /// Returns where the train is at `t`.
    #[must_use]
    pub fn position_at(&self, t: Timestamp) -> TrackPos {
        let planned = self.planned_at(t);
        let floored = match &self.floor {
            Some(floor) if is_behind(&planned, floor) => floor.clone(),
            _ => planned,
        };
        match &self.blend {
            Some(blend) if t < blend.start + EASE && same_stretch(&blend.from, &floored) => {
                let k = to_secs(t.duration_since(blend.start)) / to_secs(EASE);
                TrackPos {
                    progress: lerp(blend.from.progress, floored.progress, k.clamp(0.0, 1.0)),
                    ..floored
                }
            }
            _ => floored,
        }
    }

    /// Replaces this motion with `newer` (from fresh data at `t`) without the train jumping:
    /// it never moves backwards, and moves forwards over [`EASE`].
    #[must_use]
    pub fn reconcile(&self, newer: Self, t: Timestamp) -> Self {
        let shown = self.position_at(t);
        let target = newer.position_at(t);
        let ahead = !is_behind(&target, &shown);
        Self {
            floor: Some(shown.clone()),
            blend: (ahead && same_stretch(&shown, &target)).then_some(Blend {
                from: shown,
                start: t,
            }),
            ..newer
        }
    }

    /// Returns `true` if the train will still move after `t`.
    #[must_use]
    pub fn is_moving(&self, t: Timestamp) -> bool {
        let end = self
            .legs
            .last()
            .map(|leg| leg.arrive)
            .or(self.first_arrival);
        end.is_some_and(|end| t < end) || self.blend.as_ref().is_some_and(|b| t < b.start + EASE)
    }

    /// The position from the plan alone, before the floor and blend apply.
    fn planned_at(&self, t: Timestamp) -> TrackPos {
        let Some(arrival) = self.first_arrival else {
            return self.start.clone();
        };
        if t <= arrival {
            let span = to_secs(arrival.duration_since(self.start_time));
            let k = if span > 0.0 {
                to_secs(t.duration_since(self.start_time)) / span
            } else {
                1.0
            };
            return TrackPos {
                progress: lerp(self.start.progress, 1.0, k.clamp(0.0, 1.0)),
                ..self.start.clone()
            };
        }
        let mut at_station = TrackPos {
            progress: 1.0,
            ..self.start.clone()
        };
        for leg in &self.legs {
            if t < leg.depart {
                return at_station;
            }
            if t < leg.arrive {
                let span = to_secs(leg.arrive.duration_since(leg.depart));
                let k = to_secs(t.duration_since(leg.depart)) / span;
                return leg_pos(leg, k.clamp(0.0, 1.0));
            }
            at_station = leg_pos(leg, 1.0);
        }
        at_station
    }
}

/// Pairs each new train with the old train it continues, by shared prediction ids (which stay
/// the same across refreshes). Returns `(old index, new index)` pairs; each train is used once.
#[must_use]
pub fn match_trains(old: &[Train], new: &[Train]) -> Vec<(usize, usize)> {
    let mut used = HashSet::new();
    let mut pairs = Vec::new();
    for (n, train) in new.iter().enumerate() {
        let ids: HashSet<&str> = train.prediction_ids.iter().map(String::as_str).collect();
        let found = old.iter().enumerate().find(|(o, candidate)| {
            !used.contains(o)
                && candidate
                    .prediction_ids
                    .iter()
                    .any(|id| ids.contains(id.as_str()))
        });
        if let Some((o, _)) = found {
            used.insert(o);
            pairs.push((o, n));
        }
    }
    pairs
}

fn leg_pos(leg: &Leg, progress: f64) -> TrackPos {
    TrackPos {
        line: leg.line,
        from: leg.from.clone(),
        to: leg.to.clone(),
        progress,
    }
}

/// The line joining adjacent stations `a` and `b`: `preferred` if it does, else any that does.
fn joining_line(network: &Network, preferred: Line, a: &StationId, b: &StationId) -> Option<Line> {
    let others = network.station(a).map_or_default(|s| s.lines.clone());
    std::iter::once(preferred)
        .chain(others)
        .find(|line| network.neighbours(*line, a).contains(b))
}

/// True if `p` is the same stretch as `q`.
fn same_stretch(p: &TrackPos, q: &TrackPos) -> bool {
    p.from == q.from && p.to == q.to
}

/// True if `p` is behind `q`: earlier on the same stretch, or on the stretch leading into it.
fn is_behind(p: &TrackPos, q: &TrackPos) -> bool {
    (same_stretch(p, q) && p.progress < q.progress) || (p.to == q.from && p.from != q.to)
}

fn lerp(a: f64, b: f64, k: f64) -> f64 {
    a + (b - a) * k
}

fn to_secs(d: SignedDuration) -> f64 {
    d.as_secs_f64()
}
