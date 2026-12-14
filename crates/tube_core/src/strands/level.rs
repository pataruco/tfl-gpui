//! Rule 11 to 14: strands simplified and offset for one whole zoom level, the paths along routes,
//! and station capsules.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::offset::{offset_vectors, unfold};
use super::{CorridorId, Layout, Node, Piece, StrandParams, Topology, Vec2};
use crate::{
    LatLon, Line, MAX_ZOOM, MIN_ZOOM, ScreenPx, Station, Viewport, WorldPx, project, simplify,
};

/// Two strand ends closer than this, in pixels, already meet.
const JOIN_EPS_PX: f64 = 1e-6;

/// One vertex of a strand: a point on the curve, and how far the strand sits from it in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrandVertex {
    /// The point on the corridor's curve.
    pub pos: LatLon,
    /// The strand's offset from it, in pixels, the same at every pan and fractional zoom.
    pub offset: Vec2,
}

impl StrandVertex {
    /// Returns where the vertex is drawn in `viewport`.
    #[must_use]
    pub fn to_screen(&self, viewport: &Viewport) -> ScreenPx {
        let p = viewport.to_screen(self.pos);
        ScreenPx {
            x: p.x + self.offset.x,
            y: p.y + self.offset.y,
        }
    }

    /// Returns where the vertex is in world pixels at zoom `level`.
    #[must_use]
    pub fn world_px(&self, level: f64) -> Vec2 {
        Vec2::from(project(self.pos, level)) + self.offset
    }
}

/// A station's capsule (rule 14), as pixel offsets from the station.
#[derive(Debug, Clone, PartialEq)]
pub struct Capsule {
    /// The station.
    pub centre: LatLon,
    /// One end of the capsule, in pixels from `centre`.
    pub from: Vec2,
    /// The other end, in pixels from `centre`.
    pub to: Vec2,
    /// Every stopping strand end the capsule spans, in pixels from `centre`.
    pub ends: Vec<Vec2>,
    /// The unit normal of the main corridor at the station, along which `from` and `to` lie.
    /// A dot (`from == to`) has one too, so station names can be placed beside it (M8 rule 6).
    pub axis: Vec2,
}

impl Capsule {
    /// Returns the capsule's two ends in window pixels.
    #[must_use]
    pub fn to_screen(&self, viewport: &Viewport) -> (ScreenPx, ScreenPx) {
        let c = viewport.to_screen(self.centre);
        let at = |v: Vec2| ScreenPx {
            x: c.x + v.x,
            y: c.y + v.y,
        };
        (at(self.from), at(self.to))
    }
}

/// Every strand for one whole zoom level (rule 11).
#[derive(Debug, Clone)]
pub struct StrandLevel {
    level: u8,
    tangent_m: f64,
    reversed: Vec<bool>,
    /// `strands[corridor][line]`: vertices in the corridor's drawn direction.
    strands: Vec<BTreeMap<Line, Vec<StrandVertex>>>,
    /// The same strands as drawn: joined at virtual junctions (rule 12), so a slot change is one
    /// diagonal that belongs to one of the two strands.
    joined: Vec<BTreeMap<Line, Vec<StrandVertex>>>,
}

/// Returns the whole zoom level to draw `zoom` with: the one at or below it, clamped to
/// [`MIN_ZOOM`]..=[`MAX_ZOOM`].
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to MIN_ZOOM..=MAX_ZOOM, 10 to 17"
)]
#[must_use]
pub fn zoom_level(zoom: f64) -> u8 {
    zoom.clamp(MIN_ZOOM, MAX_ZOOM).floor() as u8
}

/// Builds every strand for zoom `level` (rule 11).
#[must_use]
pub fn build_level(t: &Topology, layout: &Layout, level: u8, p: &StrandParams) -> StrandLevel {
    let zoom = f64::from(level);
    let reversed: Vec<bool> = t.ids().map(|c| layout.reversed(c)).collect();
    let strands: Vec<BTreeMap<Line, Vec<StrandVertex>>> = t
        .ids()
        .zip(t.corridors())
        .map(|(c, corridor)| {
            let mut by_line = BTreeMap::new();
            let slots: Vec<(Line, f64)> = layout.slots(c).collect();
            if slots.is_empty() {
                return by_line;
            }
            let drawn: Vec<LatLon> = if reversed[c.index()] {
                corridor.rep.iter().rev().copied().collect()
            } else {
                corridor.rep.clone()
            };
            let world: Vec<WorldPx> = drawn.iter().map(|&ll| project(ll, zoom)).collect();
            let kept = simplify(&world, p.dp_px);
            let source: Vec<Vec2> = kept.iter().map(|&i| Vec2::from(world[i])).collect();
            for (line, d) in slots {
                by_line.insert(line, strand(&drawn, &kept, &source, d, p));
            }
            by_line
        })
        .collect();
    let joined = join_at_junctions(t, &reversed, &strands, zoom);
    StrandLevel {
        level,
        tangent_m: p.tangent_m,
        reversed,
        strands,
        joined,
    }
}

/// One end of a strand: its corridor, its line, and whether it's the last vertex (in the
/// corridor's drawn direction) rather than the first.
#[derive(Debug, Clone, Copy)]
struct StrandEnd {
    corridor: CorridorId,
    line: Line,
    last: bool,
}

/// Joins strands at virtual junctions (rule 12).
///
/// At each junction, every strand of a line that ends there is compared with the trunk's: the
/// strand most routes pass through (with two strands, the first). A strand whose end differs
/// drops its junction vertex and gets one more vertex, the trunk's end, so the slot change is
/// one diagonal on the drawn map. The trunk drops its junction vertex too when no strand meets
/// it there, so with two strands both sides lose it, as rule 12 says. A strand keeps at least
/// one vertex, so a 2-vertex strand gives up at most one end. Station ends are never touched.
fn join_at_junctions(
    t: &Topology,
    reversed: &[bool],
    strands: &[BTreeMap<Line, Vec<StrandVertex>>],
    zoom: f64,
) -> Vec<BTreeMap<Line, Vec<StrandVertex>>> {
    let mut joined = strands.to_vec();
    let through = route_passes(t);
    let mut connectors: Vec<(StrandEnd, StrandEnd)> = Vec::new();
    for ((j, _), ends) in junction_ends(t, reversed, strands) {
        let Some(trunk) = ends
            .iter()
            .copied()
            .max_by_key(|e| (through.get(&(j, e.corridor)), Reverse(e.corridor)))
        else {
            continue;
        };
        let Some(at_trunk) = end_vertex(&joined, trunk) else {
            continue;
        };
        let branches: Vec<StrandEnd> = ends
            .iter()
            .copied()
            .filter(|e| e.corridor != trunk.corridor || e.last != trunk.last)
            .filter(|&e| {
                end_vertex(&joined, e).is_some_and(|v| {
                    (v.world_px(zoom) - at_trunk.world_px(zoom)).length() > JOIN_EPS_PX
                })
            })
            .collect();
        if branches.is_empty() {
            continue;
        }
        let trunk_dropped = branches.len() + 1 == ends.len() && drop_end(&mut joined, trunk);
        for branch in branches {
            if drop_end(&mut joined, branch) || trunk_dropped {
                connectors.push((branch, trunk));
            }
        }
    }
    // Every drop is done, so each diagonal reaches the trunk's final end.
    for (branch, trunk) in connectors {
        let Some(to) = end_vertex(&joined, trunk) else {
            continue;
        };
        if let Some(strand) = strand_mut(&mut joined, branch) {
            if branch.last {
                strand.push(to);
            } else {
                strand.insert(0, to);
            }
        }
    }
    joined
}

/// Every strand end at a virtual junction, by (junction, line), in corridor order.
fn junction_ends(
    t: &Topology,
    reversed: &[bool],
    strands: &[BTreeMap<Line, Vec<StrandVertex>>],
) -> BTreeMap<(u32, Line), Vec<StrandEnd>> {
    let mut at: BTreeMap<(u32, Line), Vec<StrandEnd>> = BTreeMap::new();
    for (c, corridor) in t.ids().zip(t.corridors()) {
        let Some(&rev) = reversed.get(c.index()) else {
            continue;
        };
        for &line in strands.get(c.index()).into_iter().flat_map(BTreeMap::keys) {
            for (node, last) in [(corridor.start(!rev), false), (corridor.end(!rev), true)] {
                if let Node::Junction(j) = node {
                    at.entry((*j, line)).or_default().push(StrandEnd {
                        corridor: c,
                        line,
                        last,
                    });
                }
            }
        }
    }
    at
}

/// How many times routes pass through each (junction, corridor): from the corridor into the
/// next piece, or into the corridor from the previous one.
fn route_passes(t: &Topology) -> HashMap<(u32, CorridorId), usize> {
    let mut passes = HashMap::new();
    for route in t.routes() {
        for pair in route.windows(2) {
            let Some(corridor) = t.corridor(pair[0].corridor) else {
                continue;
            };
            if let Node::Junction(j) = corridor.end(pair[0].forward) {
                for piece in pair {
                    *passes.entry((*j, piece.corridor)).or_insert(0) += 1;
                }
            }
        }
    }
    passes
}

fn strand_mut(
    strands: &mut [BTreeMap<Line, Vec<StrandVertex>>],
    end: StrandEnd,
) -> Option<&mut Vec<StrandVertex>> {
    strands.get_mut(end.corridor.index())?.get_mut(&end.line)
}

/// The vertex at `end`.
fn end_vertex(
    strands: &[BTreeMap<Line, Vec<StrandVertex>>],
    end: StrandEnd,
) -> Option<StrandVertex> {
    let strand = strands.get(end.corridor.index())?.get(&end.line)?;
    if end.last {
        strand.last().copied()
    } else {
        strand.first().copied()
    }
}

/// Drops the vertex at `end` if the strand keeps at least one, and returns whether it did.
fn drop_end(strands: &mut [BTreeMap<Line, Vec<StrandVertex>>], end: StrandEnd) -> bool {
    let Some(strand) = strand_mut(strands, end) else {
        return false;
    };
    if strand.len() < 2 {
        return false;
    }
    if end.last {
        strand.pop();
    } else {
        strand.remove(0);
    }
    true
}

/// One line's strand: `source` (the kept vertices of `drawn`, in pixels) offset by `d`, then
/// unfolded.
fn strand(
    drawn: &[LatLon],
    kept: &[usize],
    source: &[Vec2],
    d: f64,
    p: &StrandParams,
) -> Vec<StrandVertex> {
    let offsets = offset_vectors(source, d, p.miter_max);
    let moved: Vec<Vec2> = source.iter().zip(&offsets).map(|(&s, &o)| s + o).collect();
    let unfolded = if d == 0.0 {
        (0..source.len()).collect()
    } else {
        unfold(source, &moved)
    };
    unfolded
        .into_iter()
        .map(|i| StrandVertex {
            pos: drawn[kept[i]],
            offset: offsets[i],
        })
        .collect()
}

impl StrandLevel {
    /// Returns the zoom level.
    #[must_use]
    pub fn level(&self) -> u8 {
        self.level
    }

    /// Returns `line`'s strand on corridor `c`, in the corridor's drawn direction, before it's
    /// joined to its neighbours at virtual junctions (see [`StrandLevel::strands`]).
    #[must_use]
    pub fn strand(&self, c: CorridorId, line: Line) -> Option<&[StrandVertex]> {
        self.strands.get(c.index())?.get(&line).map(Vec::as_slice)
    }

    /// Returns every strand as drawn: each (corridor, line) once (rule 16), joined at virtual
    /// junctions (rule 12).
    ///
    /// Where a line changes slot at a junction, the diagonal belongs to one of the two strands
    /// and the junction vertex is gone from both. A strand may then keep a single vertex, which
    /// draws nothing: the diagonals on either side cover it.
    pub fn strands(&self) -> impl Iterator<Item = (CorridorId, Line, &[StrandVertex])> + '_ {
        self.joined.iter().enumerate().flat_map(|(i, by_line)| {
            by_line
                .iter()
                .map(move |(&line, v)| (CorridorId::new(i), line, v.as_slice()))
        })
    }

    /// Returns `line`'s path along `route` (rule 12), or `None` if the route is empty or a piece
    /// has no strand for the line.
    ///
    /// The path follows the drawn strands (see [`StrandLevel::strands`]), so a train rides the
    /// same diagonal the map shows at a virtual junction. `t` must be the topology the level
    /// was built from; pieces of corridors the level doesn't know give `None`.
    #[must_use]
    pub fn route_path(
        &self,
        t: &Topology,
        line: Line,
        route: &[Piece],
    ) -> Option<Vec<StrandVertex>> {
        let zoom = f64::from(self.level);
        let mut path: Vec<StrandVertex> = Vec::new();
        for piece in route {
            t.corridor(piece.corridor)?;
            let strand = self.joined.get(piece.corridor.index())?.get(&line)?;
            let with_drawn = piece.forward != *self.reversed.get(piece.corridor.index())?;
            let vertices: Vec<StrandVertex> = if with_drawn {
                strand.clone()
            } else {
                strand.iter().rev().copied().collect()
            };
            // Neighbouring strands share the vertex where they meet: keep it once.
            let skip = match (path.last(), vertices.first()) {
                (Some(last), Some(first)) => {
                    (last.world_px(zoom) - first.world_px(zoom)).length() <= JOIN_EPS_PX
                }
                _ => false,
            };
            path.extend(vertices.into_iter().skip(usize::from(skip)));
        }
        (!path.is_empty()).then_some(path)
    }

    /// Returns `station`'s capsule (rule 14), or `None` if no visible line stops there.
    ///
    /// The capsule spans the end at the station of every strand whose line stops there,
    /// along the normal of the corridor with the most such ends. `t` must be the topology the
    /// level was built from; corridors the level doesn't know are skipped.
    #[must_use]
    pub fn capsule(&self, t: &Topology, station: &Station) -> Option<Capsule> {
        let zoom = f64::from(self.level);
        let node = Node::Station(station.id.clone());
        let centre = Vec2::from(project(station.pos, zoom));
        let mut ends: Vec<(CorridorId, Vec2)> = Vec::new();
        for &c in t.corridors_at(&node) {
            let corridor = t.corridor(c)?;
            let Some(&reversed) = self.reversed.get(c.index()) else {
                continue;
            };
            let drawn_forward = !reversed;
            for (line, strand) in self.strands.get(c.index()).into_iter().flatten() {
                if !station.lines.contains(line) {
                    continue;
                }
                let (Some(first), Some(last)) = (strand.first(), strand.last()) else {
                    continue;
                };
                if *corridor.start(drawn_forward) == node {
                    ends.push((c, first.world_px(zoom) - centre));
                }
                if *corridor.end(drawn_forward) == node {
                    ends.push((c, last.world_px(zoom) - centre));
                }
            }
        }
        let main = ends
            .iter()
            .map(|&(c, _)| c)
            .max_by_key(|&c| (ends.iter().filter(|(k, _)| *k == c).count(), Reverse(c)))?;
        let normal = t
            .corridor(main)?
            .tangent_from(&node, self.tangent_m)
            .perp_left();
        let along = ends.iter().map(|&(_, e)| e.dot(normal));
        let (low, high) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        });
        Some(Capsule {
            centre: station.pos,
            from: normal * low,
            to: normal * high,
            ends: ends.into_iter().map(|(_, e)| e).collect(),
            axis: normal,
        })
    }
}
