//! Side-by-side strands (milestone M7): lines that share track are drawn next to each other, like
//! on the Tube map, with station capsules spanning the strands.
//!
//! The work is split by what it depends on:
//!
//! - [`Topology`] (rules 1–7) depends only on the network. It groups edges into *corridors*,
//!   lengths of track drawn as one curve, and gives every edge a *route*: the corridors it runs
//!   along, in order. Built once at load.
//! - [`Layout`] (rules 8–10) depends on which lines are visible. It picks a drawing direction for
//!   every corridor so lines keep their side through stations, and a slot for every line on it.
//! - [`StrandLevel`] (rule 11) depends on the whole zoom level. It holds every strand simplified
//!   and offset for that level, as (latitude/longitude, pixel offset) vertices, so panning and
//!   fractional zoom cost one projection and one add per vertex, and the spacing never changes.
//!
//! Analysis runs in ground metres on the Web Mercator plane scaled to London's latitude, y down.

mod grid;
mod layout;
mod level;
pub mod offset;
pub mod parity;
mod plane;
mod tails;
mod topology;
pub mod vec2;

#[cfg(test)]
mod tests;

pub use layout::{Layout, ThroughPair, Violation};
pub use level::{Capsule, StrandLevel, StrandVertex, build_level, zoom_level};
pub use parity::ParityUnionFind;
pub use topology::{BuildReport, Corridor, Cover, RejectedMerge, Rider, Split, Topology};
pub use vec2::Vec2;

use std::collections::BTreeSet;

use crate::{Line, StationId};

/// The order lines take across a bundle, as on the Tube map (rule 10). The first line sits
/// furthest to the right of a corridor's drawn direction.
///
/// Every line is listed: rule 5 only picks express-rider hosts from here. The Mildmay sits next
/// to the District and the Lioness next to the Bakerloo, the lines whose track they share; the
/// lines that bundle with nothing come last.
pub const SLOT_ORDER: [Line; 19] = [
    Line::Metropolitan,
    Line::HammersmithCity,
    Line::Circle,
    Line::District,
    Line::Mildmay,
    Line::Piccadilly,
    Line::Jubilee,
    Line::Central,
    Line::Bakerloo,
    Line::Lioness,
    Line::Northern,
    Line::Victoria,
    Line::WaterlooCity,
    Line::Dlr,
    Line::Elizabeth,
    Line::Liberty,
    Line::Suffragette,
    Line::Weaver,
    Line::Windrush,
];

/// Returns `line`'s position in [`SLOT_ORDER`].
#[must_use]
pub fn slot_rank(line: Line) -> usize {
    SLOT_ORDER
        .iter()
        .position(|&l| l == line)
        .unwrap_or(SLOT_ORDER.len())
}

/// Returns `true` if the two lines may be drawn as one bundle (rule 1): the same line, or a pair
/// whose trains share track. [`Line::shares_track_with`] holds the table.
#[must_use]
pub fn may_share(a: Line, b: Line) -> bool {
    a.shares_track_with(b)
}

/// Returns `true` if every line of `a` may share with every line of `b`.
fn all_share(a: &BTreeSet<Line>, b: &BTreeSet<Line>) -> bool {
    a.iter().all(|&x| b.iter().all(|&y| may_share(x, y)))
}

/// The tuning constants of rule 0. [`Default`] gives the measured values.
#[derive(Debug, Clone, PartialEq)]
pub struct StrandParams {
    /// Curves are sampled this often, in metres, for "near" tests.
    pub sample_m: f64,
    /// A sample is near a curve if it's within this many metres (rule 2).
    pub tol_m: f64,
    /// Two curves run together if this share of each one's samples is near the other (rule 2).
    pub frac: f64,
    /// An express rider's skipped stations must lie this close to its curve, in metres (rule 5).
    pub station_tol_m: f64,
    /// Most host edges an express rider may span (rule 5).
    pub max_hops: usize,
    /// A Y-tail's shared run ends where the curves are this far apart, in metres (rule 7).
    pub tail_tol_m: f64,
    /// Shorter shared runs at a node aren't split off, in metres (rule 7).
    pub min_tail_m: f64,
    /// A run reaching this close to a corridor's far end covers all of it, in metres (rule 7).
    pub end_eps_m: f64,
    /// Corridor end tangents are measured this far out, in metres, or a third of the corridor
    /// if that's shorter (rule 8).
    pub tangent_m: f64,
    /// At a node where a line has more than two corridors, two of them form a through pair only
    /// if their outgoing tangents' dot product is below this (rule 8).
    pub through_dot: f64,
    /// Distance between neighbouring strands' centre lines, in pixels: line width 3 plus 1.
    pub spacing_px: f64,
    /// Longest miter, as a multiple of the offset (rule 11).
    pub miter_max: f64,
    /// Douglas–Peucker tolerance per whole zoom level, in pixels at that level (rule 11).
    pub dp_px: f64,
}

impl Default for StrandParams {
    fn default() -> Self {
        Self {
            sample_m: 10.0,
            tol_m: 30.0,
            frac: 0.9,
            station_tol_m: 60.0,
            max_hops: 12,
            tail_tol_m: 20.0,
            min_tail_m: 100.0,
            end_eps_m: 20.0,
            tangent_m: 60.0,
            through_dot: -0.5,
            spacing_px: 4.0,
            miter_max: 2.0,
            dp_px: 0.5,
        }
    }
}

/// Identifies a corridor of a [`Topology`]: its index in [`Topology::corridors`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CorridorId(u32);

impl CorridorId {
    /// Wraps an index into [`Topology::corridors`].
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a network has a few hundred corridors"
    )]
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self(index as u32)
    }

    /// Returns the index into [`Topology::corridors`].
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Where corridors meet: a station, or a virtual junction where a shared run splits (rule 7).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    /// A station.
    Station(StationId),
    /// A virtual junction, numbered from 1 in the order they were found.
    Junction(u32),
}

/// One step of an edge's route: a corridor, and whether it's travelled from its `u` end to its
/// `v` end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// The corridor.
    pub corridor: CorridorId,
    /// `true` if travelled from [`Corridor::u`] to [`Corridor::v`].
    pub forward: bool,
}
