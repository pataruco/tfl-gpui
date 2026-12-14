//! Offsetting a pixel polyline sideways (rule 11): miter joins, capped, then unfolded.

use super::Vec2;

/// Offset of a vertex whose incoming and outgoing unit left normals are `n_in` and `n_out`,
/// `d` pixels to the left.
///
/// The miter runs along the bisector. Its length is capped at `max_ratio × |d|`, so a sharp turn
/// gets a clipped miter instead of a spike. A U-turn (opposite normals) uses `n_in`.
#[must_use]
pub fn miter(n_in: Vec2, n_out: Vec2, d: f64, max_ratio: f64) -> Vec2 {
    let sum = n_in + n_out;
    let length = sum.length();
    if length < 1e-9 {
        return n_in * d;
    }
    let bisector = sum * length.recip();
    let cos_half = bisector.dot(n_in);
    let k = 1.0 / cos_half.max(1.0 / max_ratio);
    bisector * (d * k)
}

/// Returns how far each vertex of `points` moves when the polyline is offset `d` pixels to the
/// left of its direction: miters inside, each end along its own segment's normal.
///
/// A polyline with fewer than 2 points, or `d == 0`, doesn't move. Repeated points take their
/// neighbours' direction, so they don't spike.
#[must_use]
pub fn offset_vectors(points: &[Vec2], d: f64, max_ratio: f64) -> Vec<Vec2> {
    if d == 0.0 || points.len() < 2 {
        return vec![Vec2::ZERO; points.len()];
    }
    let normals = segment_normals(points);
    let mut out = Vec::with_capacity(points.len());
    out.push(normals[0] * d);
    for pair in normals.windows(2) {
        out.push(miter(pair[0], pair[1], d, max_ratio));
    }
    out.push(normals[normals.len() - 1] * d);
    out
}

/// Each segment's unit left normal. A zero-length segment has no direction of its own, so it
/// takes the nearest earlier segment's normal, or the first later one at the start; if no
/// segment has a length, every normal is zero.
fn segment_normals(points: &[Vec2]) -> Vec<Vec2> {
    let mut normals: Vec<Vec2> = points
        .windows(2)
        .map(|w| (w[1] - w[0]).unit_or_zero().perp_left())
        .collect();
    let mut previous = normals.iter().copied().find(|&n| n != Vec2::ZERO);
    for n in &mut normals {
        if *n == Vec2::ZERO {
            if let Some(p) = previous {
                *n = p;
            }
        } else {
            previous = Some(*n);
        }
    }
    normals
}

/// Offsets `points` by `d` pixels to the left of their direction; see [`offset_vectors`].
#[must_use]
pub fn offset_polyline(points: &[Vec2], d: f64, max_ratio: f64) -> Vec<Vec2> {
    points
        .iter()
        .zip(offset_vectors(points, d, max_ratio))
        .map(|(&p, v)| p + v)
        .collect()
}

/// Drops offset vertices that make a segment run backwards against its source segment, until
/// none do, and returns the indices kept. Both ends are always kept.
///
/// `source` and `offset` are the same polyline before and after offsetting, vertex for vertex.
#[must_use]
pub fn unfold(source: &[Vec2], offset: &[Vec2]) -> Vec<usize> {
    let mut kept: Vec<usize> = (0..source.len().min(offset.len())).collect();
    'pass: while kept.len() > 2 {
        for i in 0..kept.len() - 1 {
            let (a, b) = (kept[i], kept[i + 1]);
            if (source[b] - source[a]).dot(offset[b] - offset[a]) < 0.0 {
                // Drop the interior vertex of the pair, never an end point.
                let k = if i + 1 < kept.len() - 1 { i + 1 } else { i };
                if k == 0 {
                    break 'pass;
                }
                kept.remove(k);
                continue 'pass;
            }
        }
        break;
    }
    kept
}

/// Counts offset segments that run against their source segment (dot product below zero).
#[must_use]
pub fn reversed_segments(source: &[Vec2], offset: &[Vec2]) -> usize {
    source
        .windows(2)
        .zip(offset.windows(2))
        .filter(|(s, o)| (s[1] - s[0]).dot(o[1] - o[0]) < 0.0)
        .count()
}

/// Counts proper crossings between non-adjacent segments of one polyline.
#[must_use]
pub fn self_crossings(points: &[Vec2]) -> usize {
    let segments: Vec<(Vec2, Vec2)> = points.windows(2).map(|w| (w[0], w[1])).collect();
    let mut count = 0;
    for (i, &(a, b)) in segments.iter().enumerate() {
        for &(c, d) in segments.iter().skip(i + 2) {
            if a.x.max(b.x) < c.x.min(d.x) || c.x.max(d.x) < a.x.min(b.x) {
                continue;
            }
            if a.y.max(b.y) < c.y.min(d.y) || c.y.max(d.y) < a.y.min(b.y) {
                continue;
            }
            let (ab, cd) = (b - a, d - c);
            let straddles_cd = ab.cross(c - a) * ab.cross(d - a) < 0.0;
            let straddles_ab = cd.cross(a - c) * cd.cross(b - c) < 0.0;
            if straddles_cd && straddles_ab {
                count += 1;
            }
        }
    }
    count
}
