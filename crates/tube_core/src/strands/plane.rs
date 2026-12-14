//! The analysis plane (rule 0): Web Mercator scaled to ground metres at London's latitude, y down,
//! plus the polyline helpers the topology needs.

use std::f64::consts::PI;

use super::Vec2;
use crate::{LatLon, TILE_SIZE, WorldPx, project, unproject};

/// Radius of the Web Mercator sphere, in metres.
const EARTH_RADIUS_M: f64 = 6_378_137.0;

/// The latitude the plane is true to scale at.
const LONDON_LATITUDE: f64 = 51.5;

/// Ground metres per world pixel at zoom 0, at London's latitude.
fn metres_per_px0() -> f64 {
    2.0 * PI * EARTH_RADIUS_M * LONDON_LATITUDE.to_radians().cos() / TILE_SIZE
}

/// Projects `ll` to the analysis plane, in ground metres.
pub(crate) fn to_m(ll: LatLon) -> Vec2 {
    Vec2::from(project(ll, 0.0)) * metres_per_px0()
}

/// The inverse of [`to_m`].
pub(crate) fn from_m(p: Vec2) -> LatLon {
    let k = metres_per_px0().recip();
    unproject(
        WorldPx {
            x: p.x * k,
            y: p.y * k,
        },
        0.0,
    )
}

/// Distance from `p` to the segment `a`–`b`, and where along it (0–1) the nearest point is.
pub(crate) fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> (f64, f64) {
    let dir = b - a;
    let length_sq = dir.dot(dir);
    let along = if length_sq == 0.0 {
        0.0
    } else {
        ((p - a).dot(dir) / length_sq).clamp(0.0, 1.0)
    };
    ((p - (a + dir * along)).length(), along)
}

/// Length of a polyline.
pub(crate) fn length(points: &[Vec2]) -> f64 {
    points.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}

/// Samples a polyline every `step` (each segment cut into whole steps, at least one), keeping
/// the first point and every vertex.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a segment holds a few thousand steps at most"
)]
pub(crate) fn densify(points: &[Vec2], step: f64) -> Vec<Vec2> {
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let mut out = vec![first];
    for w in points.windows(2) {
        let d = w[1] - w[0];
        let n = ((d.length() / step).floor() as usize).max(1);
        out.extend((1..=n).map(|k| w[0] + d * (k as f64 / n as f64)));
    }
    out
}

/// The point at arc length `s` along a polyline, clamped to its ends.
pub(crate) fn point_at(points: &[Vec2], s: f64) -> Vec2 {
    let mut remaining = s;
    for w in points.windows(2) {
        let step = (w[1] - w[0]).length();
        if remaining <= step && step > 0.0 {
            return w[0] + (w[1] - w[0]) * (remaining / step);
        }
        remaining -= step;
    }
    points.last().copied().unwrap_or_default()
}

/// Where `p` projects onto a polyline: (arc length of the nearest point, distance to it).
pub(crate) fn project_onto(points: &[Vec2], p: Vec2) -> (f64, f64) {
    let (mut best_d, mut best_s, mut s0) = (f64::INFINITY, 0.0, 0.0);
    for w in points.windows(2) {
        let (d, t) = segment_distance(p, w[0], w[1]);
        let step = (w[1] - w[0]).length();
        if d < best_d {
            (best_d, best_s) = (d, s0 + t * step);
        }
        s0 += step;
    }
    (best_s, best_d)
}

/// A polyline kept both in ground metres (for analysis) and as latitude/longitude (for drawing).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rep {
    pub(crate) m: Vec<Vec2>,
    pub(crate) ll: Vec<LatLon>,
}

impl Rep {
    /// Wraps a latitude/longitude path.
    pub(crate) fn from_ll(ll: &[LatLon]) -> Self {
        Self {
            m: ll.iter().copied().map(to_m).collect(),
            ll: ll.to_vec(),
        }
    }

    /// The same polyline, the other way round.
    pub(crate) fn reversed(&self) -> Self {
        Self {
            m: self.m.iter().rev().copied().collect(),
            ll: self.ll.iter().rev().copied().collect(),
        }
    }

    /// Length in metres.
    pub(crate) fn length(&self) -> f64 {
        length(&self.m)
    }

    /// Splits at arc length `s` into (head, tail), both holding the cut point. Past the end,
    /// the head is the whole polyline and the tail is its last point twice.
    pub(crate) fn cut(&self, s: f64) -> (Self, Self) {
        let mut acc = 0.0;
        for i in 0..self.m.len().saturating_sub(1) {
            let (a, b) = (self.m[i], self.m[i + 1]);
            let step = (b - a).length();
            if acc + step >= s && step > 0.0 {
                let p = a + (b - a) * ((s - acc) / step);
                let ll = from_m(p);
                let mut head = Self {
                    m: self.m[..=i].to_vec(),
                    ll: self.ll[..=i].to_vec(),
                };
                head.m.push(p);
                head.ll.push(ll);
                let mut tail = Self {
                    m: vec![p],
                    ll: vec![ll],
                };
                tail.m.extend_from_slice(&self.m[i + 1..]);
                tail.ll.extend_from_slice(&self.ll[i + 1..]);
                return (head, tail);
            }
            acc += step;
        }
        let last = Self {
            m: self.m.last().map_or_default(|&p| vec![p, p]),
            ll: self.ll.last().map_or_default(|&p| vec![p, p]),
        };
        (self.clone(), last)
    }

    /// Moves the first point to `to`'s first point.
    pub(crate) fn start_at(&mut self, to: &Self) {
        if let (Some(m), Some(ll), Some(&tm), Some(&tll)) = (
            self.m.first_mut(),
            self.ll.first_mut(),
            to.m.first(),
            to.ll.first(),
        ) {
            (*m, *ll) = (tm, tll);
        }
    }

    /// Moves the first point to `to`'s last point.
    pub(crate) fn start_at_end_of(&mut self, to: &Self) {
        if let (Some(m), Some(ll), Some(&tm), Some(&tll)) = (
            self.m.first_mut(),
            self.ll.first_mut(),
            to.m.last(),
            to.ll.last(),
        ) {
            (*m, *ll) = (tm, tll);
        }
    }
}
