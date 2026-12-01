//! The one place that turns "line L between stations A and B" into a path on screen.
//!
//! Drawing, train placement and (later) hit-testing all go through [`Geometry::screen_path`],
//! so real track curves (M6) and side-by-side strands (M7) only change this module.

use crate::{Line, Network, ScreenPx, StationId, TrackPos, Viewport};

/// The network plus everything needed to draw its paths on screen.
#[derive(Debug, Clone)]
pub struct Geometry {
    network: Network,
}

impl Geometry {
    /// Wraps a network.
    #[must_use]
    pub fn new(network: Network) -> Self {
        Self { network }
    }

    /// Returns the network.
    #[must_use]
    pub fn network(&self) -> &Network {
        &self.network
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
        self.network
            .path(line, a, b)
            .map_or_default(|path| path.into_iter().map(|ll| viewport.to_screen(ll)).collect())
    }

    /// Returns where `pos` is in window pixels, or `None` if its stations aren't adjacent.
    #[must_use]
    pub fn position(&self, pos: &TrackPos, viewport: &Viewport) -> Option<ScreenPx> {
        let path = self.screen_path(pos.line, &pos.from, &pos.to, viewport);
        (!path.is_empty()).then(|| point_along(&path, pos.progress))
    }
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
