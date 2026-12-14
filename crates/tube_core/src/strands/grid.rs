//! A uniform grid over polyline segments, for "how far is the nearest segment" queries (rule 2).

use std::collections::HashMap;

use super::Vec2;
use super::plane::segment_distance;

/// Segments of one or more polylines, bucketed by grid cell.
#[derive(Debug, Clone, Default)]
pub(crate) struct SegGrid {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<(Vec2, Vec2)>>,
}

impl SegGrid {
    /// Cell size used for ground-metre polylines.
    pub(crate) const METRES: f64 = 50.0;

    /// Creates a grid of `points`' segments with square cells `cell` units wide.
    pub(crate) fn of(cell: f64, points: &[Vec2]) -> Self {
        let mut grid = Self {
            cell,
            cells: HashMap::new(),
        };
        grid.add(points);
        grid
    }

    /// Adds `points`' segments.
    pub(crate) fn add(&mut self, points: &[Vec2]) {
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (x0, x1) = (self.index(a.x.min(b.x)), self.index(a.x.max(b.x)));
            let (y0, y1) = (self.index(a.y.min(b.y)), self.index(a.y.max(b.y)));
            for gx in x0..=x1 {
                for gy in y0..=y1 {
                    self.cells.entry((gx, gy)).or_default().push((a, b));
                }
            }
        }
    }

    /// Returns the distance from `p` to the nearest segment if it's at most `r`, else infinity.
    pub(crate) fn nearest(&self, p: Vec2, r: f64) -> f64 {
        let mut best = f64::INFINITY;
        for gx in self.index(p.x - r)..=self.index(p.x + r) {
            for gy in self.index(p.y - r)..=self.index(p.y + r) {
                for &(a, b) in self.cells.get(&(gx, gy)).into_iter().flatten() {
                    best = best.min(segment_distance(p, a, b).0);
                }
            }
        }
        if best <= r { best } else { f64::INFINITY }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "coordinates are metres or pixels in London, far inside i64"
    )]
    fn index(&self, v: f64) -> i64 {
        (v / self.cell).floor() as i64
    }
}

/// Share of `samples` within `tol` of the grid's segments.
#[expect(
    clippy::cast_precision_loss,
    reason = "sample counts are far below 2^52"
)]
pub(crate) fn near_frac(samples: &[Vec2], grid: &SegGrid, tol: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let near = samples
        .iter()
        .filter(|&&p| grid.nearest(p, tol) <= tol)
        .count();
    near as f64 / samples.len() as f64
}
