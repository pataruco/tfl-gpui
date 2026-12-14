//! Rules 2–7: corridors, express riders and Y-tails. Zoom- and visibility-independent.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::grid::{SegGrid, near_frac};
use super::plane::{self, Rep};
use super::{
    CorridorId, Node, Piece, SLOT_ORDER, StrandParams, Vec2, all_share, may_share, slot_rank,
};
use crate::{LatLon, Line, Network, StationId};

/// A length of track drawn as one curve, joining two nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct Corridor {
    /// One end.
    pub u: Node,
    /// The other end.
    pub v: Node,
    /// The curve, from `u` to `v`.
    pub rep: Vec<LatLon>,
    /// The same curve in ground metres.
    m: Vec<Vec2>,
    length_m: f64,
}

impl Corridor {
    fn new(u: Node, v: Node, rep: Rep) -> Self {
        let length_m = rep.length();
        Self {
            u,
            v,
            rep: rep.ll,
            m: rep.m,
            length_m,
        }
    }

    /// Length of the curve in metres.
    #[must_use]
    pub fn length_m(&self) -> f64 {
        self.length_m
    }

    /// The node a piece starts from: `u` if travelled forward, else `v`.
    #[must_use]
    pub fn start(&self, forward: bool) -> &Node {
        if forward { &self.u } else { &self.v }
    }

    /// The node a piece ends at: `v` if travelled forward, else `u`.
    #[must_use]
    pub fn end(&self, forward: bool) -> &Node {
        if forward { &self.v } else { &self.u }
    }

    /// Unit direction leaving `node` along the curve, measured to the point `tangent_m` out (or a
    /// third of the way, if that's nearer), in the y-down metre plane.
    pub(crate) fn tangent_from(&self, node: &Node, tangent_m: f64) -> Vec2 {
        let from_node: Vec<Vec2> = if self.u == *node {
            self.m.clone()
        } else {
            self.m.iter().rev().copied().collect()
        };
        let Some(&first) = from_node.first() else {
            return Vec2::ZERO;
        };
        let reach = tangent_m.min(self.length_m / 3.0);
        (plane::point_at(&from_node, reach) - first).unit_or_zero()
    }
}

/// An edge that became an express rider on another line's corridors (rule 5).
#[derive(Debug, Clone, PartialEq)]
pub struct Rider {
    /// The edge's index in [`Network::edges`].
    pub edge: usize,
    /// The edge's line.
    pub line: Line,
    /// The line whose corridors it rides.
    pub host: Line,
    /// The edge's first station.
    pub a: StationId,
    /// The edge's second station.
    pub b: StationId,
    /// How many host edges it spans.
    pub hops: usize,
    /// Host curve length over the edge's own curve length.
    pub length_ratio: f64,
    /// Largest gap, as a share of the edge, between where a skipped station falls on the host
    /// chain and where it projects onto the edge's own curve.
    pub max_progress_err: f64,
}

/// A Y-tail split: two corridors leaving a node together, cut at a new junction (rule 7).
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    /// The node the shared run starts from.
    pub at: Node,
    /// The new junction's number, as in [`Node::Junction`].
    pub junction: u32,
    /// How far each corridor stayed with the other, in metres.
    pub run_m: [f64; 2],
    /// Lines on the shared run.
    pub lines: BTreeSet<Line>,
}

/// A corridor wholly covered by another that runs on past its far end (rule 7).
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    /// The node both start from.
    pub at: Node,
    /// The covered corridor's far end, where the longer one now joins it.
    pub joined_at: Node,
    /// Length of the covered run, in metres.
    pub run_m: f64,
}

/// Two edges between the same stations that weren't merged (rule 3), for logs and tests.
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedMerge {
    /// The first edge's line.
    pub a_line: Line,
    /// The second edge's line.
    pub b_line: Line,
    /// One station.
    pub u: StationId,
    /// The other station.
    pub v: StationId,
    /// Share of each edge's samples near the other.
    pub near: [f64; 2],
    /// Whether rule 1 allowed the merge.
    pub may_share: bool,
}

/// What [`Topology::build`] decided, for tests and logs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildReport {
    /// Express riders, in edge order.
    pub riders: Vec<Rider>,
    /// Y-tail splits, in the order made.
    pub splits: Vec<Split>,
    /// Covered corridors, in the order joined.
    pub covers: Vec<Cover>,
    /// Same-pair edges of different lines left apart.
    pub rejected: Vec<RejectedMerge>,
}

/// The zoom-independent topology (rules 3–7), built once at load.
#[derive(Debug, Clone)]
pub struct Topology {
    corridors: Vec<Corridor>,
    lines: Vec<BTreeSet<Line>>,
    /// Indexed like [`Network::edges`].
    routes: Vec<Vec<Piece>>,
    at_node: HashMap<Node, Vec<CorridorId>>,
    /// What the build decided.
    pub report: BuildReport,
}

/// Returned for corridors that don't exist.
static NO_LINES: BTreeSet<Line> = BTreeSet::new();

impl Topology {
    /// Builds corridors and routes for every edge of `net`.
    ///
    /// An edge whose stations aren't in the network, or whose path is empty, gets an empty route.
    #[must_use]
    pub fn build(net: &Network, p: &StrandParams) -> Self {
        let mut work = Work::new(net, p);
        work.pair_corridors();
        work.express_riders();
        work.split_tails();
        work.finish()
    }

    /// Returns every corridor; a [`CorridorId`] indexes this.
    #[must_use]
    pub fn corridors(&self) -> &[Corridor] {
        &self.corridors
    }

    /// Returns a corridor, or `None` if there's no such corridor.
    #[must_use]
    pub fn corridor(&self, c: CorridorId) -> Option<&Corridor> {
        self.corridors.get(c.index())
    }

    /// Returns every corridor id, in order.
    pub fn ids(&self) -> impl Iterator<Item = CorridorId> + '_ {
        (0..self.corridors.len()).map(CorridorId::new)
    }

    /// Returns edge `edge`'s route: the corridors it runs along from its `a` to its `b`.
    #[must_use]
    pub fn route(&self, edge: usize) -> &[Piece] {
        self.routes.get(edge).map_or(&[], Vec::as_slice)
    }

    /// Returns every edge's route, indexed like [`Network::edges`].
    pub(super) fn routes(&self) -> &[Vec<Piece>] {
        &self.routes
    }

    /// Returns every line on a corridor, visible or not (rule 6).
    #[must_use]
    pub fn lines(&self, c: CorridorId) -> &BTreeSet<Line> {
        self.lines.get(c.index()).unwrap_or(&NO_LINES)
    }

    /// Returns the corridors with an end at `node`, in id order.
    #[must_use]
    pub fn corridors_at(&self, node: &Node) -> &[CorridorId] {
        self.at_node.get(node).map_or(&[], Vec::as_slice)
    }
}

/// A node while building: stations by their index in sorted id order, so ordering by index is
/// ordering by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum WorkNode {
    Station(usize),
    Junction(u32),
}

/// An edge prepared for analysis.
#[derive(Debug)]
pub(super) struct WorkEdge {
    pub(super) line: Line,
    pub(super) a: usize,
    pub(super) b: usize,
    /// The edge's own curve, from `a` to `b`.
    pub(super) rep: Rep,
    pub(super) samples: Vec<Vec2>,
    pub(super) length: f64,
    pub(super) grid: SegGrid,
}

/// A corridor while building. Dead corridors keep their slot so ids stay put.
#[derive(Debug, Clone)]
pub(super) struct WorkCorridor {
    pub(super) u: WorkNode,
    pub(super) v: WorkNode,
    /// Edges whose own curve this corridor is drawn from.
    pub(super) members: Vec<usize>,
    /// Lines added by riding (rule 5) or by a tail split (rule 7).
    pub(super) riders: BTreeSet<Line>,
    pub(super) rep: Option<Rep>,
}

/// Everything [`Topology::build`] works on.
#[derive(Debug)]
pub(super) struct Work<'p> {
    pub(super) p: &'p StrandParams,
    pub(super) station_ids: Vec<StationId>,
    station_m: Vec<Vec2>,
    pub(super) edges: Vec<Option<WorkEdge>>,
    pub(super) corridors: Vec<WorkCorridor>,
    /// `(corridor index, forward)` per edge.
    pub(super) routes: Vec<Vec<(usize, bool)>>,
    pub(super) report: BuildReport,
}

impl<'p> Work<'p> {
    fn new(net: &Network, p: &'p StrandParams) -> Self {
        let mut station_ids: Vec<StationId> = net.stations().iter().map(|s| s.id.clone()).collect();
        station_ids.sort();
        station_ids.dedup();
        let index: HashMap<&StationId, usize> = station_ids
            .iter()
            .enumerate()
            .map(|(i, s)| (s, i))
            .collect();
        let station_m = station_ids
            .iter()
            .map(|id| net.station(id).map_or(Vec2::ZERO, |s| plane::to_m(s.pos)))
            .collect();
        let edges = net
            .edges()
            .iter()
            .map(|e| {
                let (&a, &b) = (index.get(&e.a)?, index.get(&e.b)?);
                if e.path.is_empty() {
                    return None;
                }
                let rep = Rep::from_ll(&e.path);
                Some(WorkEdge {
                    line: e.line,
                    a,
                    b,
                    samples: plane::densify(&rep.m, p.sample_m),
                    length: rep.length(),
                    grid: SegGrid::of(SegGrid::METRES, &rep.m),
                    rep,
                })
            })
            .collect();
        Self {
            p,
            station_ids,
            station_m,
            edges,
            corridors: Vec::new(),
            routes: vec![Vec::new(); net.edges().len()],
            report: BuildReport::default(),
        }
    }

    fn edge(&self, i: usize) -> &WorkEdge {
        self.edges[i]
            .as_ref()
            .expect("only edges with data join corridors")
    }

    /// Lines on a corridor: its members' and its riders' (rule 6).
    pub(super) fn lines(&self, c: usize) -> BTreeSet<Line> {
        let corridor = &self.corridors[c];
        corridor
            .members
            .iter()
            .map(|&e| self.edge(e).line)
            .chain(corridor.riders.iter().copied())
            .collect()
    }

    /// A corridor is live if it has a curve and at least one line.
    pub(super) fn is_live(&self, c: usize) -> bool {
        let corridor = &self.corridors[c];
        corridor.rep.is_some() && (!corridor.members.is_empty() || !corridor.riders.is_empty())
    }

    pub(super) fn public_node(&self, n: WorkNode) -> Node {
        match n {
            WorkNode::Station(i) => Node::Station(self.station_ids[i].clone()),
            WorkNode::Junction(j) => Node::Junction(j),
        }
    }

    /// Rule 2: the share of `e`'s samples near `f`, and of `f`'s near `e`.
    fn mutual(&self, e: usize, f: usize) -> [f64; 2] {
        let (e, f) = (self.edge(e), self.edge(f));
        [
            near_frac(&e.samples, &f.grid, self.p.tol_m),
            near_frac(&f.samples, &e.grid, self.p.tol_m),
        ]
    }

    /// Mean distance from `f`'s samples to `e`'s curve, each capped at 500 m.
    #[expect(
        clippy::cast_precision_loss,
        reason = "sample counts are far below 2^52"
    )]
    fn mean_distance(&self, f: usize, e: usize) -> f64 {
        const CAP_M: f64 = 500.0;
        let (f, e) = (self.edge(f), self.edge(e));
        let total: f64 = f
            .samples
            .iter()
            .map(|&q| {
                let near = e.grid.nearest(q, self.p.tol_m);
                if near.is_finite() {
                    near
                } else {
                    e.grid.nearest(q, CAP_M).min(CAP_M)
                }
            })
            .sum();
        total / f.samples.len().max(1) as f64
    }

    /// Rule 3: the member with the least summed mean distance to the others, ties by slot
    /// order, oriented `u`→`v`.
    fn choose_rep(&mut self, c: usize) {
        let members = &self.corridors[c].members;
        let score = |e: usize| -> f64 {
            members
                .iter()
                .filter(|&&f| f != e)
                .map(|&f| self.mean_distance(f, e))
                .sum()
        };
        let best = members
            .iter()
            .map(|&e| (score(e), slot_rank(self.edge(e).line), e))
            .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
            .map(|(_, _, e)| e);
        let rep = best.map(|e| {
            let edge = self.edge(e);
            if WorkNode::Station(edge.a) == self.corridors[c].u {
                edge.rep.clone()
            } else {
                edge.rep.reversed()
            }
        });
        self.corridors[c].rep = rep;
    }

    /// Rule 3: one corridor per cluster of same-pair edges that run together and may share.
    fn pair_corridors(&mut self) {
        let mut groups: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
        for (i, e) in self.edges.iter().enumerate() {
            if let Some(e) = e {
                groups
                    .entry((e.a.min(e.b), e.a.max(e.b)))
                    .or_default()
                    .push(i);
            }
        }
        for ((u, v), mut es) in groups {
            es.sort_by_key(|&e| slot_rank(self.edge(e).line));
            let clusters = self.cluster(u, v, &es);
            for members in clusters {
                let id = self.corridors.len();
                for &e in &members {
                    self.routes[e] = vec![(id, self.edge(e).a == u)];
                }
                self.corridors.push(WorkCorridor {
                    u: WorkNode::Station(u),
                    v: WorkNode::Station(v),
                    members,
                    riders: BTreeSet::new(),
                    rep: None,
                });
            }
        }
        for c in 0..self.corridors.len() {
            self.choose_rep(c);
        }
    }

    /// Groups one station pair's edges, ordered by first member.
    fn cluster(&mut self, u: usize, v: usize, es: &[usize]) -> Vec<Vec<usize>> {
        let mut parent: Vec<usize> = (0..es.len()).collect();
        for i in 0..es.len() {
            for j in i + 1..es.len() {
                let (li, lj) = (self.edge(es[i]).line, self.edge(es[j]).line);
                let near = self.mutual(es[i], es[j]);
                let share = may_share(li, lj);
                if near[0].min(near[1]) >= self.p.frac && share {
                    let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
                    parent[ri] = rj;
                } else if li != lj {
                    self.report.rejected.push(RejectedMerge {
                        a_line: li,
                        b_line: lj,
                        u: self.station_ids[u].clone(),
                        v: self.station_ids[v].clone(),
                        near,
                        may_share: share,
                    });
                }
            }
        }
        let mut clusters: Vec<(usize, Vec<usize>)> = Vec::new();
        for (i, &e) in es.iter().enumerate() {
            let r = root(&mut parent, i);
            match clusters.iter_mut().find(|(k, _)| *k == r) {
                Some((_, members)) => members.push(e),
                None => clusters.push((r, vec![e])),
            }
        }
        clusters.into_iter().map(|(_, members)| members).collect()
    }

    /// Rule 5: express riders. Every edge is tested against the corridors as they stand after
    /// rule 3, then all riders are applied together.
    fn express_riders(&mut self) {
        let graph = self.line_graph();
        let mut found: Vec<(Rider, Vec<(usize, bool)>)> = Vec::new();
        for e in 0..self.edges.len() {
            if self.edges[e].is_none() {
                continue;
            }
            let mut best: Option<(Line, Candidate)> = None;
            for host in SLOT_ORDER {
                let Some(candidate) = self.rider_candidate(e, host, &graph) else {
                    continue;
                };
                if best
                    .as_ref()
                    .is_none_or(|(_, b)| candidate.hops.len() > b.hops.len())
                {
                    best = Some((host, candidate));
                }
            }
            if let Some((host, candidate)) = best {
                found.push((self.rider(e, host, &candidate), candidate.pieces));
            }
        }
        for (rider, pieces) in found {
            if let Some(&(old, _)) = self.routes[rider.edge].first() {
                self.corridors[old].members.retain(|&m| m != rider.edge);
            }
            for &(c, _) in &pieces {
                self.corridors[c].riders.insert(rider.line);
            }
            self.routes[rider.edge] = pieces;
            self.report.riders.push(rider);
        }
        for c in 0..self.corridors.len() {
            if self.corridors[c].rep.is_some() && !self.corridors[c].members.is_empty() {
                self.choose_rep(c);
            }
        }
    }

    /// Each line's adjacency: station → sorted (neighbour, edge).
    fn line_graph(&self) -> LineGraph {
        let mut graph = LineGraph::new();
        for (i, e) in self.edges.iter().enumerate() {
            let Some(e) = e else { continue };
            let g = graph.entry(e.line).or_default();
            g.entry(e.a).or_default().push((e.b, i));
            g.entry(e.b).or_default().push((e.a, i));
        }
        for g in graph.values_mut() {
            for adjacent in g.values_mut() {
                adjacent.sort_unstable();
            }
        }
        graph
    }

    /// Tests edge `e` as a rider on `host` (rule 5).
    fn rider_candidate(&self, e: usize, host: Line, graph: &LineGraph) -> Option<Candidate> {
        let edge = self.edge(e);
        let g = graph.get(&host)?;
        if host == edge.line
            || !may_share(edge.line, host)
            || !g.contains_key(&edge.a)
            || !g.contains_key(&edge.b)
        {
            return None;
        }
        let hops = bfs_chain(g, edge.a, edge.b, self.p.max_hops)?;
        if hops.len() < 2 {
            return None;
        }
        // Skipped stations project onto the edge in order, and close to it.
        let projections: Vec<(f64, f64)> = hops[..hops.len() - 1]
            .iter()
            .map(|&(_, t, _)| plane::project_onto(&edge.rep.m, self.station_m[t]))
            .collect();
        let monotonic = projections.windows(2).all(|w| w[0].0 < w[1].0);
        let close = projections.iter().all(|&(_, d)| d <= self.p.station_tol_m);
        if !monotonic || !close {
            return None;
        }
        let pieces: Vec<(usize, bool)> = hops
            .iter()
            .map(|&(s, _, host_edge)| {
                let c = self.routes[host_edge][0].0;
                (c, self.corridors[c].u == WorkNode::Station(s))
            })
            .collect();
        let only = BTreeSet::from([edge.line]);
        if !pieces
            .iter()
            .all(|&(c, _)| all_share(&only, &self.lines(c)))
        {
            return None;
        }
        let mut chain: Vec<Vec2> = Vec::new();
        for &(c, forward) in &pieces {
            let rep = self.corridors[c].rep.as_ref()?;
            if forward {
                chain.extend_from_slice(&rep.m);
            } else {
                chain.extend(rep.m.iter().rev());
            }
        }
        let near_chain = near_frac(
            &edge.samples,
            &SegGrid::of(SegGrid::METRES, &chain),
            self.p.tol_m,
        );
        let chain_near = near_frac(
            &plane::densify(&chain, self.p.sample_m),
            &edge.grid,
            self.p.tol_m,
        );
        (near_chain.min(chain_near) >= self.p.frac).then_some(Candidate {
            hops,
            pieces,
            projections,
        })
    }

    /// Describes an accepted rider.
    fn rider(&self, e: usize, host: Line, candidate: &Candidate) -> Rider {
        let edge = self.edge(e);
        let length = |c: usize| self.corridors[c].rep.as_ref().map_or(0.0, Rep::length);
        let total: f64 = candidate.pieces.iter().map(|&(c, _)| length(c)).sum();
        let mut acc = 0.0;
        let mut max_err = 0.0_f64;
        for (&(c, _), &(s, _)) in candidate.pieces.iter().zip(&candidate.projections) {
            acc += length(c);
            max_err = max_err.max((acc / total - s / edge.length).abs());
        }
        Rider {
            edge: e,
            line: edge.line,
            host,
            a: self.station_ids[edge.a].clone(),
            b: self.station_ids[edge.b].clone(),
            hops: candidate.hops.len(),
            length_ratio: total / edge.length,
            max_progress_err: max_err,
        }
    }

    /// Drops dead corridors (keeping the live ones in id order) and converts to the public form.
    fn finish(self) -> Topology {
        let mut new_id = vec![None; self.corridors.len()];
        let mut corridors = Vec::new();
        let mut lines = Vec::new();
        for c in 0..self.corridors.len() {
            if !self.is_live(c) {
                continue;
            }
            let corridor = &self.corridors[c];
            let Some(rep) = corridor.rep.clone() else {
                continue;
            };
            new_id[c] = Some(CorridorId::new(corridors.len()));
            corridors.push(Corridor::new(
                self.public_node(corridor.u),
                self.public_node(corridor.v),
                rep,
            ));
            lines.push(self.lines(c));
        }
        let routes = self
            .routes
            .iter()
            .map(|route| {
                route
                    .iter()
                    .filter_map(|&(c, forward)| {
                        Some(Piece {
                            corridor: new_id[c]?,
                            forward,
                        })
                    })
                    .collect()
            })
            .collect();
        let mut at_node: HashMap<Node, Vec<CorridorId>> = HashMap::new();
        for (i, c) in corridors.iter().enumerate() {
            at_node
                .entry(c.u.clone())
                .or_default()
                .push(CorridorId::new(i));
            if c.v != c.u {
                at_node
                    .entry(c.v.clone())
                    .or_default()
                    .push(CorridorId::new(i));
            }
        }
        Topology {
            corridors,
            lines,
            routes,
            at_node,
            report: self.report,
        }
    }
}

/// A host chain an edge could ride.
#[derive(Debug)]
struct Candidate {
    /// `(from station, to station, host edge)` per hop.
    hops: Vec<(usize, usize, usize)>,
    pieces: Vec<(usize, bool)>,
    /// Where each skipped station projects onto the edge: (arc length, distance).
    projections: Vec<(f64, f64)>,
}

/// Each line's adjacency: station → sorted (neighbour, edge).
type LineGraph = HashMap<Line, HashMap<usize, Vec<(usize, usize)>>>;

/// Finds `x`'s cluster in a plain union-find, halving paths as it goes.
fn root(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

/// Breadth-first shortest chain from `a` to `b` on one line, at most `max_hops` long:
/// `(from, to, edge)` per hop.
fn bfs_chain(
    g: &HashMap<usize, Vec<(usize, usize)>>,
    a: usize,
    b: usize,
    max_hops: usize,
) -> Option<Vec<(usize, usize, usize)>> {
    let mut prev: HashMap<usize, Option<(usize, usize)>> = HashMap::from([(a, None)]);
    let mut queue = VecDeque::from([(a, 0)]);
    while let Some((s, hops)) = queue.pop_front() {
        if s == b {
            break;
        }
        if hops >= max_hops {
            continue;
        }
        for &(t, edge) in g.get(&s).into_iter().flatten() {
            if let Entry::Vacant(slot) = prev.entry(t) {
                slot.insert(Some((s, edge)));
                queue.push_back((t, hops + 1));
            }
        }
    }
    prev.get(&b)?;
    let mut chain = Vec::new();
    let mut s = b;
    while let Some(&Some((p, edge))) = prev.get(&s) {
        chain.push((p, s, edge));
        s = p;
    }
    chain.reverse();
    Some(chain)
}
