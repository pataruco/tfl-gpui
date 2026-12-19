//! The one place that turns "line L between stations A and B" into a path on screen.
//!
//! Drawing, train placement and (later) hit-testing all go through [`Geometry`], so real track
//! curves (M6) and side-by-side strands (M7) only change this module.
//!
//! Lines that share track are drawn side by side (M7, see [`crate::strands`]). The strands are
//! simplified and offset once per whole zoom level and stored as (latitude/longitude, pixel
//! offset) vertices. Drawing at any pan or fractional zoom then costs one projection and one add
//! per vertex, nothing jitters, and the spacing between strands is the same at every zoom.

use std::collections::{BTreeSet, HashMap};

use crate::strands::{
    Capsule, Layout, StrandLevel, StrandParams, StrandVertex, Topology, build_level, zoom_level,
};
use crate::{Line, MAX_ZOOM, MIN_ZOOM, Network, ScreenPx, StationId, TrackPos, Viewport};

/// The network plus everything needed to draw its paths on screen.
#[derive(Debug, Clone)]
pub struct Geometry {
    network: Network,
    params: StrandParams,
    /// Corridors and routes (rules 1–7), built once.
    topology: Topology,
    /// The lines shown.
    visible: BTreeSet<Line>,
    /// Drawing directions and slots for the visible lines (rules 8–10).
    layout: Layout,
    /// One per whole zoom level, [`MIN_ZOOM`] first (rule 11).
    levels: Vec<StrandLevel>,
    /// Each station's capsule per level, [`MIN_ZOOM`] first (rule 14). Stations where no
    /// visible line stops have none.
    capsules: Vec<HashMap<StationId, Capsule>>,
}

impl Geometry {
    /// Wraps a network, building its strands for every zoom level with all lines visible.
    #[must_use]
    pub fn new(network: Network) -> Self {
        let params = StrandParams::default();
        let topology = Topology::build(&network, &params);
        // Nothing visible yet: cheap to lay out, and replaced straight away.
        let layout = Layout::new(&topology, &BTreeSet::new(), &params);
        let mut geometry = Self {
            network,
            params,
            topology,
            visible: BTreeSet::new(),
            layout,
            levels: Vec::new(),
            capsules: Vec::new(),
        };
        geometry.set_visible(&Line::ALL.into_iter().collect());
        geometry
    }

    /// Returns the network.
    #[must_use]
    pub fn network(&self) -> &Network {
        &self.network
    }

    /// Shows only the `visible` lines: slots rebalance and hidden lines draw nothing (rule 15).
    pub fn set_visible(&mut self, visible: &BTreeSet<Line>) {
        let (t, p) = (&self.topology, &self.params);
        self.visible.clone_from(visible);
        self.layout = Layout::new(t, visible, p);
        self.levels = levels()
            .map(|level| build_level(t, &self.layout, level, p))
            .collect();
        self.capsules = self
            .levels
            .iter()
            .map(|level| {
                self.network
                    .stations()
                    .iter()
                    .filter_map(|s| Some((s.id.clone(), level.capsule(t, s)?)))
                    .collect()
            })
            .collect();
    }

    /// Returns the lines shown.
    #[must_use]
    pub fn visible(&self) -> &BTreeSet<Line> {
        &self.visible
    }

    /// Returns the corridors and routes the strands are built from.
    #[must_use]
    pub fn topology(&self) -> &Topology {
        &self.topology
    }

    /// Returns the drawing directions and slots of the visible lines.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Returns the strands drawn at `zoom`: those of the whole level at or below it, clamped to
    /// [`MIN_ZOOM`]..=[`MAX_ZOOM`].
    #[must_use]
    pub fn level(&self, zoom: f64) -> &StrandLevel {
        // `levels` holds every level from MIN_ZOOM to MAX_ZOOM (built in `new`, rebuilt whole
        // in `set_visible`), and `level_index` stays within them.
        &self.levels[level_index(zoom)]
    }

    /// Returns the path of `line` from `a` to `b` in window pixels, along the line's own strand
    /// (rule 12), or an empty path if they aren't adjacent on that line or the line is hidden.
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
        let route = self.topology.route(index);
        let Some(path) = self
            .level(viewport.zoom)
            .route_path(&self.topology, line, route)
        else {
            return Vec::new();
        };
        let to_screen = |v: &StrandVertex| v.to_screen(viewport);
        if reversed {
            path.iter().rev().map(to_screen).collect()
        } else {
            path.iter().map(to_screen).collect()
        }
    }

    /// Returns where `pos` is in window pixels, or `None` if its stations aren't adjacent.
    ///
    /// If `pos.line` is hidden, the train is on borrowed track (a fallback edge of another
    /// line): it's drawn on the first visible line, in [`Line`] order, that joins the same two
    /// stations, or not at all if none does. Drawing and hit-testing both come through here, so
    /// they agree.
    #[must_use]
    pub fn position(&self, pos: &TrackPos, viewport: &Viewport) -> Option<ScreenPx> {
        let line = if self.visible.contains(&pos.line) {
            pos.line
        } else {
            self.visible
                .iter()
                .copied()
                .find(|&line| self.network.find_edge(line, &pos.from, &pos.to).is_some())?
        };
        let path = self.screen_path(line, &pos.from, &pos.to, viewport);
        (!path.is_empty()).then(|| point_along(&path, pos.progress))
    }

    /// Returns every strand to draw, in window pixels: each (corridor, visible line) once
    /// (rule 16).
    pub fn strands<'a>(
        &'a self,
        viewport: &'a Viewport,
    ) -> impl Iterator<Item = (Line, Vec<ScreenPx>)> + 'a {
        self.level(viewport.zoom)
            .strands()
            .map(move |(_, line, strand)| {
                (line, strand.iter().map(|v| v.to_screen(viewport)).collect())
            })
    }

    /// Returns the two ends of `station`'s capsule in window pixels (rule 14), or `None` if
    /// there's no such station or no visible line stops there. The ends are equal when only one
    /// strand stops there.
    #[must_use]
    pub fn capsule(
        &self,
        station: &StationId,
        viewport: &Viewport,
    ) -> Option<(ScreenPx, ScreenPx)> {
        let capsule = self
            .capsules
            .get(level_index(viewport.zoom))?
            .get(station)?;
        Some(capsule.to_screen(viewport))
    }

    /// Returns every station's capsule at the whole level of `zoom`, or `None` if no level is
    /// built.
    pub(crate) fn capsules_at(&self, zoom: f64) -> Option<&HashMap<StationId, Capsule>> {
        self.capsules.get(level_index(zoom))
    }
}

/// The first whole zoom level strands are built for.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "MIN_ZOOM is a small whole number"
)]
fn first_level() -> u8 {
    MIN_ZOOM as u8
}

/// Index into the per-level stores for `zoom`: its whole level, clamped to the levels built.
fn level_index(zoom: f64) -> usize {
    usize::from(zoom_level(zoom).saturating_sub(first_level()))
}

/// Every whole zoom level strands are built for, [`MIN_ZOOM`] to [`MAX_ZOOM`].
fn levels() -> std::ops::RangeInclusive<u8> {
    first_level()..=zoom_level(MAX_ZOOM)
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
