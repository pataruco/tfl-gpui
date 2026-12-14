//! Rule 7: Y-tails. Two corridors that leave a node together are split where they part, at a
//! virtual junction, so the shared run is drawn as one corridor.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem::swap;

use super::all_share;
use super::grid::SegGrid;
use super::plane::{self, Rep};
use super::topology::{Cover, Split, Work, WorkCorridor, WorkNode};
use crate::Line;

/// Most splits made; the real network needs about 30.
const MAX_SPLITS: usize = 200;

/// How far two corridors leaving one node stay within the tail tolerance of each other.
#[derive(Debug, Clone, Copy)]
struct Runs {
    run_c: f64,
    run_d: f64,
    len_c: f64,
    len_d: f64,
}

/// The pair to split next.
#[derive(Debug, Clone, Copy)]
struct Tail {
    key: f64,
    at: WorkNode,
    c: usize,
    d: usize,
    run_c: f64,
    run_d: f64,
    whole_c: bool,
    whole_d: bool,
}

/// Results kept between rounds. Curves never change once made, so neither do their runs.
#[derive(Debug, Default)]
struct TailCache {
    grids: HashMap<usize, SegGrid>,
    runs: HashMap<(WorkNode, usize, usize), Runs>,
    /// Pairs where one corridor covers the other up to a station: a rider question.
    excluded: HashSet<(usize, usize)>,
}

impl Work<'_> {
    /// Splits Y-tails, longest shared run first, until none qualifies.
    pub(super) fn split_tails(&mut self) {
        let mut cache = TailCache::default();
        let mut junctions = 0;
        for _ in 0..MAX_SPLITS {
            let Some(tail) = self.find_tail(&mut cache) else {
                break;
            };
            self.apply_tail(tail, &mut cache, &mut junctions);
        }
    }

    /// Finds the qualifying pair with the longest shared run (the first one, on ties).
    fn find_tail(&self, cache: &mut TailCache) -> Option<Tail> {
        let mut order: Vec<WorkNode> = Vec::new();
        let mut at: HashMap<WorkNode, Vec<usize>> = HashMap::new();
        for c in (0..self.corridors.len()).filter(|&c| self.is_live(c)) {
            for n in [self.corridors[c].u, self.corridors[c].v] {
                at.entry(n)
                    .or_insert_with(|| {
                        order.push(n);
                        Vec::new()
                    })
                    .push(c);
            }
        }
        let mut best: Option<Tail> = None;
        for s in order {
            let cs = &at[&s];
            for (i, &c) in cs.iter().enumerate() {
                for &d in &cs[i + 1..] {
                    if let Some(tail) = self.tail_between(cache, s, c, d)
                        && best.is_none_or(|b| tail.key > b.key)
                    {
                        best = Some(tail);
                    }
                }
            }
        }
        best
    }

    /// Tests whether corridors `c` and `d`, both ending at `s`, form a Y-tail there.
    fn tail_between(&self, cache: &mut TailCache, s: WorkNode, c: usize, d: usize) -> Option<Tail> {
        if cache.excluded.contains(&(c.min(d), c.max(d))) {
            return None;
        }
        let (cc, dd) = (&self.corridors[c], &self.corridors[d]);
        let same_pair = (cc.u == dd.u && cc.v == dd.v) || (cc.u == dd.v && cc.v == dd.u);
        if !all_share(&self.lines(c), &self.lines(d)) {
            return None;
        }
        let runs = self.runs(cache, s, c, d)?;
        let p = self.p;
        if runs.run_c.min(runs.run_d) < p.min_tail_m {
            return None;
        }
        let whole_c = runs.run_c >= runs.len_c - p.end_eps_m;
        let whole_d = runs.run_d >= runs.len_d - p.end_eps_m;
        if (whole_c && whole_d) || (same_pair && (whole_c || whole_d)) {
            return None;
        }
        Some(Tail {
            key: runs.run_c.min(runs.run_d),
            at: s,
            c,
            d,
            run_c: runs.run_c,
            run_d: runs.run_d,
            whole_c,
            whole_d,
        })
    }

    /// How far `c` and `d` stay together leaving `s`, cached.
    fn runs(&self, cache: &mut TailCache, s: WorkNode, c: usize, d: usize) -> Option<Runs> {
        if let Some(&runs) = cache.runs.get(&(s, c, d)) {
            return Some(runs);
        }
        let (rc, rd) = (self.rep_from(c, s)?, self.rep_from(d, s)?);
        for (k, rep) in [(c, &rc), (d, &rd)] {
            cache
                .grids
                .entry(k)
                .or_insert_with(|| SegGrid::of(SegGrid::METRES, &rep.m));
        }
        let (gc, gd) = (cache.grids.get(&c)?, cache.grids.get(&d)?);
        let runs = Runs {
            run_c: self.run_length(&rc, gd),
            run_d: self.run_length(&rd, gc),
            len_c: rc.length(),
            len_d: rd.length(),
        };
        cache.runs.insert((s, c, d), runs);
        Some(runs)
    }

    /// Arc length from the start of `rep` to its last sample of the first run within the tail
    /// tolerance of `other`.
    fn run_length(&self, rep: &Rep, other: &SegGrid) -> f64 {
        let samples = plane::densify(&rep.m, self.p.sample_m);
        let Some(&first) = samples.first() else {
            return 0.0;
        };
        let (mut s, mut run, mut prev) = (0.0, 0.0, first);
        for p in samples {
            s += (p - prev).length();
            prev = p;
            if other.nearest(p, self.p.tail_tol_m) <= self.p.tail_tol_m {
                run = s;
            } else {
                break;
            }
        }
        run
    }

    /// Corridor `c`'s curve oriented to start at `s`.
    fn rep_from(&self, c: usize, s: WorkNode) -> Option<Rep> {
        let corridor = &self.corridors[c];
        let rep = corridor.rep.as_ref()?;
        Some(if corridor.u == s {
            rep.clone()
        } else {
            rep.reversed()
        })
    }

    /// Corridor `c`'s end that isn't `s`.
    fn far_end(&self, c: usize, s: WorkNode) -> WorkNode {
        let corridor = &self.corridors[c];
        if corridor.u == s {
            corridor.v
        } else {
            corridor.u
        }
    }

    fn apply_tail(&mut self, tail: Tail, cache: &mut TailCache, junctions: &mut u32) {
        let Tail {
            at: s,
            mut c,
            mut d,
            mut run_c,
            mut run_d,
            whole_c,
            whole_d,
            ..
        } = tail;
        // When one side is whole, make it `c`.
        let whole_c = if whole_d && !whole_c {
            swap(&mut c, &mut d);
            swap(&mut run_c, &mut run_d);
            true
        } else {
            whole_c
        };
        if whole_c {
            if matches!(self.far_end(c, s), WorkNode::Station(_)) {
                cache.excluded.insert((c.min(d), c.max(d)));
            } else {
                self.join_covered(s, c, d, run_c);
            }
            return;
        }
        let (lines_c, lines_d) = (self.lines(c).len(), self.lines(d).len());
        if lines_d > lines_c || (lines_d == lines_c && d < c) {
            swap(&mut c, &mut d);
            swap(&mut run_c, &mut run_d);
        }
        *junctions += 1;
        self.split_at_junction(s, (c, run_c), (d, run_d), *junctions);
    }

    /// `d` covers all of `c` and runs on past `c`'s far end, a junction: `d` becomes `c` plus
    /// the rest.
    fn join_covered(&mut self, s: WorkNode, c: usize, d: usize, run_c: f64) {
        let (Some(rc), Some(rd)) = (self.rep_from(c, s), self.rep_from(d, s)) else {
            return;
        };
        let (far_c, far_d) = (self.far_end(c, s), self.far_end(d, s));
        let Some(&c_end) = rc.m.last() else {
            return;
        };
        let (along, _) = plane::project_onto(&rd.m, c_end);
        let (_, mut d_rest) = rd.cut(along);
        d_rest.start_at_end_of(&rc);
        let lines_d = self.lines(d);
        let d2 = self.new_corridor(far_c, far_d, d_rest, lines_d.clone());
        self.corridors[c].riders.extend(lines_d);
        let c_from_s = self.corridors[c].u == s;
        let seq = if self.corridors[d].u == s {
            [(c, c_from_s), (d2, true)]
        } else {
            [(d2, false), (c, !c_from_s)]
        };
        self.replace_in_routes(d, &seq);
        self.kill(d);
        self.report.covers.push(Cover {
            at: self.public_node(s),
            joined_at: self.public_node(far_c),
            run_m: run_c,
        });
    }

    /// Both corridors part: cut `c` at its run into a shared corridor from `s` to a new junction
    /// plus the rest, and start the rest of `d` at the same junction.
    fn split_at_junction(
        &mut self,
        s: WorkNode,
        (c, run_c): (usize, f64),
        (d, run_d): (usize, f64),
        number: u32,
    ) {
        let (Some(rc), Some(rd)) = (self.rep_from(c, s), self.rep_from(d, s)) else {
            return;
        };
        let (far_c, far_d) = (self.far_end(c, s), self.far_end(d, s));
        let junction = WorkNode::Junction(number);
        let (shared, c_rest) = rc.cut(run_c);
        let (_, mut d_rest) = rd.cut(run_d);
        d_rest.start_at(&c_rest);
        let (lines_c, lines_d) = (self.lines(c), self.lines(d));
        let lines: BTreeSet<Line> = lines_c.union(&lines_d).copied().collect();
        let shared = self.new_corridor(s, junction, shared, lines.clone());
        let c2 = self.new_corridor(junction, far_c, c_rest, lines_c);
        let d2 = self.new_corridor(junction, far_d, d_rest, lines_d);
        for (old, rest) in [(c, c2), (d, d2)] {
            let seq = if self.corridors[old].u == s {
                [(shared, true), (rest, true)]
            } else {
                [(rest, false), (shared, false)]
            };
            self.replace_in_routes(old, &seq);
            self.kill(old);
        }
        self.report.splits.push(Split {
            at: self.public_node(s),
            junction: number,
            run_m: [run_c, run_d],
            lines,
        });
    }

    fn new_corridor(&mut self, u: WorkNode, v: WorkNode, rep: Rep, lines: BTreeSet<Line>) -> usize {
        self.corridors.push(WorkCorridor {
            u,
            v,
            members: Vec::new(),
            riders: lines,
            rep: Some(rep),
        });
        self.corridors.len() - 1
    }

    fn kill(&mut self, c: usize) {
        let corridor = &mut self.corridors[c];
        corridor.rep = None;
        corridor.members.clear();
        corridor.riders.clear();
    }

    /// Replaces corridor `old` in every route by `seq`, given in `old`'s `u`→`v` direction.
    fn replace_in_routes(&mut self, old: usize, seq: &[(usize, bool)]) {
        for route in &mut self.routes {
            if !route.iter().any(|&(c, _)| c == old) {
                continue;
            }
            let mut out = Vec::with_capacity(route.len() + seq.len());
            for &(c, forward) in route.iter() {
                if c != old {
                    out.push((c, forward));
                } else if forward {
                    out.extend_from_slice(seq);
                } else {
                    out.extend(seq.iter().rev().map(|&(p, f)| (p, !f)));
                }
            }
            *route = out;
        }
    }
}
