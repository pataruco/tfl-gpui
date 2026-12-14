//! The one place that turns "line L between stations A and B" into a path on screen.
//!
//! Drawing, train placement and (later) hit-testing all go through [`Geometry`], so real track
//! curves (M6) and side-by-side strands (M7) only change this module.
//!
//! Real curves have thousands of points, most of them invisible when zoomed out: at zoom 10 a
//! whole Tube station-to-station curve can fit in a few pixels. So each edge's path is simplified
//! once per whole zoom level, and drawing uses the copy for the current level.

use crate::{
    LatLon, Line, MAX_ZOOM, MIN_ZOOM, Network, ScreenPx, StationId, TrackPos, Viewport, project,
    simplify,
};

/// How far, in pixels at a level's own zoom, a simplified path may stray from the real one.
/// Drawn up to one level deeper (2× larger), that stays under a pixel.
const SIMPLIFY_TOLERANCE_PX: f64 = 0.5;

/// The network plus everything needed to draw its paths on screen.
#[derive(Debug, Clone)]
pub struct Geometry {
    network: Network,
    /// `levels[edge][z]`: that edge's path simplified for zoom `MIN_ZOOM + z`.
    levels: Vec<Vec<Vec<LatLon>>>,
}

impl Geometry {
    /// Wraps a network, simplifying every edge's path for each zoom level.
    #[must_use]
    pub fn new(network: Network) -> Self {
        let levels = network
            .edges()
            .iter()
            .map(|edge| {
                let world: Vec<_> = edge.path.iter().map(|&ll| project(ll, 0.0)).collect();
                zoom_levels()
                    .map(|zoom| {
                        // At zoom 0 the world is 256 px wide, so a pixel at `zoom` is 2^-zoom.
                        let tolerance = SIMPLIFY_TOLERANCE_PX * (-zoom).exp2();
                        simplify(&world, tolerance)
                            .into_iter()
                            .map(|i| edge.path[i])
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Self { network, levels }
    }

    /// Returns the network.
    #[must_use]
    pub fn network(&self) -> &Network {
        &self.network
    }

    /// Returns edge `index`'s path simplified for drawing at `zoom`, in the edge's stored
    /// direction; empty if there's no such edge.
    #[must_use]
    pub fn edge_path(&self, index: usize, zoom: f64) -> &[LatLon] {
        self.levels
            .get(index)
            .and_then(|levels| levels.get(level_of(zoom)))
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the path of `line` from `a` to `b` in window pixels, or an empty path if they
    /// aren't adjacent on that line.
    #[must_use]
    pub fn screen_path(
        &self,
        line: Line,
        a: &StationId,
        b: &StationId,
        viewport: &Viewport,
    ) -> Vec<ScreenPx> {
        let Some((index, reversed)) = self.network.find_edge(line, a, b) else {
            return Vec::new();
        };
        let path = self.edge_path(index, viewport.zoom);
        let to_screen = |ll: &LatLon| viewport.to_screen(*ll);
        if reversed {
            path.iter().rev().map(to_screen).collect()
        } else {
            path.iter().map(to_screen).collect()
        }
    }

    /// Returns where `pos` is in window pixels, or `None` if its stations aren't adjacent.
    #[must_use]
    pub fn position(&self, pos: &TrackPos, viewport: &Viewport) -> Option<ScreenPx> {
        let path = self.screen_path(pos.line, &pos.from, &pos.to, viewport);
        (!path.is_empty()).then(|| point_along(&path, pos.progress))
    }
}

/// The whole zoom levels paths are simplified for.
fn zoom_levels() -> impl Iterator<Item = f64> {
    std::iter::successors(Some(MIN_ZOOM), |z| (*z < MAX_ZOOM).then_some(z + 1.0))
}

/// Index of the simplified copy to draw at `zoom`: the whole level at or below it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=(MAX_ZOOM - MIN_ZOOM), a handful of levels"
)]
fn level_of(zoom: f64) -> usize {
    (zoom.clamp(MIN_ZOOM, MAX_ZOOM) - MIN_ZOOM).floor() as usize
}

/// Returns the point `progress` (0.0–1.0, clamped) of the way along `path`, by distance.
///
/// # Panics
///
/// Panics if `path` is empty: callers must check, as [`Geometry::position`] does.
#[must_use]
pub fn point_along(path: &[ScreenPx], progress: f64) -> ScreenPx {
    assert!(!path.is_empty(), "point_along needs at least one point");
    let length = |a: ScreenPx, b: ScreenPx| (b.x - a.x).hypot(b.y - a.y);
    let total: f64 = path.windows(2).map(|w| length(w[0], w[1])).sum();
    let mut remaining = progress.clamp(0.0, 1.0) * total;
    for w in path.windows(2) {
        let step = length(w[0], w[1]);
        if remaining <= step && step > 0.0 {
            let t = remaining / step;
            return ScreenPx {
                x: w[0].x + (w[1].x - w[0].x) * t,
                y: w[0].y + (w[1].y - w[0].y) * t,
            };
        }
        remaining -= step;
    }
    path[path.len() - 1]
}
