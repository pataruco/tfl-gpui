//! What the pointer is over, and how a hover tooltip words an arrival time (M9).
//!
//! Hit-testing runs on screen positions the app already has: a point per train, and each
//! station's capsule as its two ends (see [`crate::Geometry::capsule`]). A train within
//! [`TRAIN_HIT_PX`] of the cursor wins over a station within [`STATION_HIT_PX`]; among several
//! of a kind the nearest wins.

use std::fmt;

use jiff::SignedDuration;

use crate::ScreenPx;

/// How close, in pixels, the cursor must be to a train's centre to hover it. A little under a
/// train dot's diameter, so the whole dot and a thin margin around it count.
pub const TRAIN_HIT_PX: f64 = 8.0;

/// How close, in pixels, the cursor must be to a station capsule's centre segment to hover it:
/// about the capsule's outline width, so the visible capsule and a thin margin count.
pub const STATION_HIT_PX: f64 = 6.0;

/// Below this many seconds to go, a train is "due" rather than a number of minutes.
pub const DUE_BELOW_S: f64 = 30.0;

/// What the cursor is over: an index into the slice passed to [`nearest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hit {
    /// The train at this index of `trains`.
    Train(usize),
    /// The station at this index of `stations`.
    Station(usize),
}

/// Returns what `cursor` is over.
///
/// 1. The nearest train within [`TRAIN_HIT_PX`] of its point, if any.
/// 2. Otherwise the nearest station within [`STATION_HIT_PX`] of its capsule's centre segment
///    (`stations` holds each capsule's two ends; a dot has equal ends).
/// 3. Otherwise `None`.
///
/// Distances on the limit count as inside. Equal distances go to the lower index, so the result
/// never depends on anything but the inputs.
#[must_use]
pub fn nearest(
    trains: &[ScreenPx],
    stations: &[(ScreenPx, ScreenPx)],
    cursor: ScreenPx,
) -> Option<Hit> {
    let train = closest(trains.iter().map(|&p| distance(cursor, p)), TRAIN_HIT_PX);
    if let Some(i) = train {
        return Some(Hit::Train(i));
    }
    closest(
        stations
            .iter()
            .map(|&(a, b)| segment_distance(cursor, a, b)),
        STATION_HIT_PX,
    )
    .map(Hit::Station)
}

/// Returns the index of the smallest distance not above `limit`, the first on a tie.
fn closest(distances: impl Iterator<Item = f64>, limit: f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, d) in distances.enumerate() {
        // `d <= limit` is false for NaN, so a broken point never wins.
        if d <= limit && best.is_none_or(|(_, b)| d < b) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Returns the distance from `p` to the segment from `a` to `b`: to the nearest point on it,
/// which is an end when `p` lies beyond that end. A segment with equal ends is a point.
fn segment_distance(p: ScreenPx, a: ScreenPx, b: ScreenPx) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_sq = dx * dx + dy * dy;
    if length_sq <= 0.0 {
        return distance(p, a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / length_sq).clamp(0.0, 1.0);
    distance(
        p,
        ScreenPx {
            x: a.x + dx * t,
            y: a.y + dy * t,
        },
    )
}

fn distance(p: ScreenPx, q: ScreenPx) -> f64 {
    (q.x - p.x).hypot(q.y - p.y)
}

/// How long until a train reaches a stop, as a station board shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Countdown {
    /// Less than [`DUE_BELOW_S`] to go, or already past (late data).
    Due,
    /// This many whole minutes to go; never 0.
    Minutes(u32),
}

impl Countdown {
    /// Words `until` (the time from now to the arrival; negative if it has passed) the way the
    /// tooltip shows it.
    ///
    /// 1. Under [`DUE_BELOW_S`], including any negative time, it's [`Countdown::Due`]. Late data
    ///    therefore reads "due" rather than a negative number.
    /// 2. Otherwise minutes are rounded to the nearest whole minute, halves up, and never below
    ///    one: 30–89 s is "1 min", 90–149 s is "2 min". Rounding (not flooring) keeps the shown
    ///    time within 30 s of the prediction either way, which is the step TfL's data moves in,
    ///    and makes "1 min" follow "due" without a gap.
    #[must_use]
    pub fn until(until: SignedDuration) -> Self {
        let secs = until.as_secs_f64();
        // `secs < DUE_BELOW_S` is false for NaN, which can't come from a duration anyway.
        if secs < DUE_BELOW_S {
            return Self::Due;
        }
        let minutes = (secs / 60.0).round().clamp(1.0, f64::from(u32::MAX));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=u32::MAX and already rounded"
        )]
        Self::Minutes(minutes as u32)
    }
}

impl fmt::Display for Countdown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Due => f.pad("due"),
            Self::Minutes(m) => f.pad(&format!("{m} min")),
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::{Countdown, Hit, nearest, segment_distance};
    use crate::ScreenPx;

    const CURSOR: ScreenPx = ScreenPx { x: 100.0, y: 100.0 };

    /// A point `dx` pixels to the right of the cursor.
    fn right(dx: f64) -> ScreenPx {
        ScreenPx {
            x: CURSOR.x + dx,
            y: CURSOR.y,
        }
    }

    /// A dot station (both capsule ends equal) `dx` pixels to the right of the cursor.
    fn dot(dx: f64) -> (ScreenPx, ScreenPx) {
        (right(dx), right(dx))
    }

    #[test]
    fn train_beats_station() {
        assert_eq!(
            nearest(&[right(7.0)], &[dot(2.0)], CURSOR),
            Some(Hit::Train(0))
        );
    }

    #[test]
    fn station_when_no_train_close() {
        assert_eq!(
            nearest(&[right(9.0)], &[dot(5.0)], CURSOR),
            Some(Hit::Station(0))
        );
    }

    #[test]
    fn nothing_far() {
        assert_eq!(nearest(&[right(9.0)], &[dot(7.0)], CURSOR), None);
    }

    #[test]
    fn empty_inputs() {
        assert_eq!(nearest(&[], &[], CURSOR), None);
        assert_eq!(nearest(&[right(1.0)], &[], CURSOR), Some(Hit::Train(0)));
        assert_eq!(nearest(&[], &[dot(1.0)], CURSOR), Some(Hit::Station(0)));
    }

    #[test]
    fn limits_are_inclusive() {
        assert_eq!(nearest(&[right(8.0)], &[], CURSOR), Some(Hit::Train(0)));
        assert_eq!(nearest(&[], &[dot(6.0)], CURSOR), Some(Hit::Station(0)));
    }

    #[test]
    fn nearest_train_among_many() {
        let trains = [right(7.5), right(-3.0), right(20.0), right(5.0)];
        assert_eq!(nearest(&trains, &[], CURSOR), Some(Hit::Train(1)));
    }

    #[test]
    fn nearest_station_among_many() {
        let stations = [dot(5.5), dot(-4.0), dot(2.5), dot(30.0)];
        assert_eq!(nearest(&[], &stations, CURSOR), Some(Hit::Station(2)));
    }

    #[test]
    fn ties_go_to_the_lower_index() {
        let trains = [right(30.0), right(4.0), right(-4.0)];
        assert_eq!(nearest(&trains, &[], CURSOR), Some(Hit::Train(1)));
        let stations = [dot(-3.0), dot(3.0)];
        assert_eq!(nearest(&[], &stations, CURSOR), Some(Hit::Station(0)));
    }

    #[test]
    fn far_train_does_not_hide_a_station() {
        // Trains only win within their own limit; a farther one leaves the station.
        assert_eq!(
            nearest(&[right(8.5)], &[dot(1.0)], CURSOR),
            Some(Hit::Station(0))
        );
    }

    #[test]
    fn capsule_counts_its_whole_segment() {
        // A long vertical capsule whose centre (15 px) and ends (10 and 40 px) are all beyond the
        // limit, but whose segment passes 3 px from the cursor.
        let capsule = (
            ScreenPx { x: 103.0, y: 90.0 },
            ScreenPx { x: 103.0, y: 140.0 },
        );
        assert_eq!(nearest(&[], &[capsule], CURSOR), Some(Hit::Station(0)));
        // Beyond its end, distance is to the end, not to the infinite line.
        let short = (
            ScreenPx { x: 100.0, y: 60.0 },
            ScreenPx { x: 100.0, y: 93.0 },
        );
        assert_eq!(nearest(&[], &[short], CURSOR), None);
    }

    #[test]
    fn segment_distance_cases() {
        let a = ScreenPx { x: 0.0, y: 0.0 };
        let b = ScreenPx { x: 10.0, y: 0.0 };
        let close = |p: ScreenPx, want: f64| {
            let got = segment_distance(p, a, b);
            assert!((got - want).abs() < 1e-9, "{p:?}: {got} != {want}");
        };
        close(ScreenPx { x: 5.0, y: 3.0 }, 3.0); // Beside the middle.
        close(ScreenPx { x: -3.0, y: 4.0 }, 5.0); // Before `a`.
        close(ScreenPx { x: 13.0, y: -4.0 }, 5.0); // After `b`.
        close(ScreenPx { x: 7.0, y: 0.0 }, 0.0); // On it.
        // Equal ends: the distance to the point.
        let got = segment_distance(ScreenPx { x: 3.0, y: 4.0 }, a, a);
        assert!((got - 5.0).abs() < 1e-9);
    }

    fn countdown(secs: i64) -> String {
        Countdown::until(SignedDuration::from_secs(secs)).to_string()
    }

    #[test]
    fn countdown_due_under_30_s() {
        assert_eq!(countdown(0), "due");
        assert_eq!(countdown(29), "due");
        assert_eq!(
            Countdown::until(SignedDuration::from_millis(29_999)),
            Countdown::Due
        );
    }

    #[test]
    fn countdown_negative_and_stale_are_due() {
        assert_eq!(countdown(-1), "due");
        assert_eq!(countdown(-600), "due");
        assert_eq!(countdown(i64::MIN / 2), "due");
    }

    #[test]
    fn countdown_rounds_to_nearest_minute() {
        assert_eq!(countdown(30), "1 min");
        assert_eq!(countdown(89), "1 min");
        assert_eq!(countdown(90), "2 min");
        assert_eq!(countdown(149), "2 min");
        assert_eq!(countdown(150), "3 min");
        assert_eq!(countdown(600), "10 min");
    }

    #[test]
    fn countdown_huge_is_clamped() {
        assert_eq!(
            Countdown::until(SignedDuration::MAX),
            Countdown::Minutes(u32::MAX)
        );
    }
}
