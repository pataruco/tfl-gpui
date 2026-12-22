//! Rules 8–10: through pairs, corridor orientation and slots. Depends on the visible lines.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{CorridorId, Node, ParityUnionFind, StrandParams, Topology, slot_rank};
use crate::Line;

/// Weight of an orientation constraint where either corridor carries a single line: it only
/// matters if nothing heavier decides.
const SINGLE_LINE_WEIGHT: f64 = 1e-3;

/// A line running through a node from one corridor into another (rule 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThroughPair {
    /// The line.
    pub line: Line,
    /// The node it runs through.
    pub at: Node,
    /// The corridor it arrives on.
    pub into: CorridorId,
    /// The corridor it leaves on.
    pub out: CorridorId,
}

/// An orientation constraint the layout couldn't meet (rule 9).
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    /// The corridor arrived on.
    pub into: CorridorId,
    /// The corridor left on.
    pub out: CorridorId,
    /// Where they meet.
    pub at: Node,
    /// The constraint's weight: shared metres, or 0.001 for a single-line join.
    pub weight: f64,
}

/// Drawing direction and slots for every corridor, given the visible lines.
#[derive(Debug, Clone)]
pub struct Layout {
    /// `true` if a corridor is drawn from `v` to `u`.
    pub(super) flip: Vec<bool>,
    /// Each visible line's offset in pixels, left of the drawn direction.
    pub(super) slots: Vec<BTreeMap<Line, f64>>,
    pub(super) through: Vec<ThroughPair>,
    /// Constraints skipped because they contradict heavier ones.
    pub violations: Vec<Violation>,
}

impl Layout {
    /// Lays out `t` showing only the `visible` lines (rule 15).
    #[must_use]
    pub fn new(t: &Topology, visible: &BTreeSet<Line>, p: &StrandParams) -> Self {
        let shown: Vec<Vec<Line>> = t
            .ids()
            .map(|c| {
                let mut lines: Vec<Line> = t.lines(c).intersection(visible).copied().collect();
                lines.sort_by_key(|&l| slot_rank(l));
                lines
            })
            .collect();
        let through = through_pairs(t, &shown, p);
        let (flip, violations) = orient(t, &shown, &through);
        let slots = shown
            .iter()
            .map(|lines| slots(lines, p.spacing_px))
            .collect();
        Self {
            flip,
            slots,
            through,
            violations,
        }
    }

    /// Returns `line`'s offset on corridor `c` in pixels, left of the drawn direction, or `None`
    /// if the line isn't shown there.
    #[must_use]
    pub fn slot(&self, c: CorridorId, line: Line) -> Option<f64> {
        self.slots.get(c.index())?.get(&line).copied()
    }

    /// Returns the visible lines on `c` and their offsets, in slot order ([`super::SLOT_ORDER`]).
    pub fn slots(&self, c: CorridorId) -> impl Iterator<Item = (Line, f64)> + use<> {
        let mut slots: Vec<(Line, f64)> = self
            .slots
            .get(c.index())
            .into_iter()
            .flat_map(|slots| slots.iter().map(|(&l, &d)| (l, d)))
            .collect();
        slots.sort_by_key(|&(l, _)| slot_rank(l));
        slots.into_iter()
    }

    /// Returns `true` if `c` is drawn from its `v` end to its `u` end.
    #[must_use]
    pub fn reversed(&self, c: CorridorId) -> bool {
        self.flip.get(c.index()).copied().unwrap_or(false)
    }

    /// Returns every through pair of the visible lines.
    #[must_use]
    pub fn through_pairs(&self) -> &[ThroughPair] {
        &self.through
    }

    /// Returns the through pairs where a line changes side: its offset, taken relative to the
    /// direction of travel, has opposite signs on the two corridors.
    #[must_use]
    pub fn side_flips(&self, t: &Topology) -> Vec<ThroughPair> {
        // +1 if the corridor is drawn towards `at`, else -1.
        let towards = |c: CorridorId, at: &Node| -> Option<f64> {
            let corridor = t.corridor(c)?;
            Some(if corridor.end(!self.reversed(c)) == at {
                1.0
            } else {
                -1.0
            })
        };
        self.through
            .iter()
            .filter(|tp| {
                let side = || -> Option<(f64, f64)> {
                    let into = self.slot(tp.into, tp.line)? * towards(tp.into, &tp.at)?;
                    let out = self.slot(tp.out, tp.line)? * -towards(tp.out, &tp.at)?;
                    Some((into, out))
                };
                side().is_some_and(|(into, out)| into * out < 0.0)
            })
            .cloned()
            .collect()
    }
}

/// Offsets for lines already in slot order (rule 10).
#[expect(
    clippy::cast_precision_loss,
    reason = "a corridor carries at most 18 lines"
)]
fn slots(lines: &[Line], spacing: f64) -> BTreeMap<Line, f64> {
    let middle = (lines.len() as f64 - 1.0) / 2.0;
    lines
        .iter()
        .enumerate()
        .map(|(i, &l)| (l, (i as f64 - middle) * spacing))
        .collect()
}

/// Rule 8: for each visible line and node, the pairs of its corridors that run through.
fn through_pairs(t: &Topology, shown: &[Vec<Line>], p: &StrandParams) -> Vec<ThroughPair> {
    let mut at: BTreeMap<(Line, &Node), Vec<CorridorId>> = BTreeMap::new();
    for c in t.ids() {
        let Some(corridor) = t.corridor(c) else {
            continue;
        };
        for &line in &shown[c.index()] {
            at.entry((line, &corridor.u)).or_default().push(c);
            at.entry((line, &corridor.v)).or_default().push(c);
        }
    }
    let mut out = Vec::new();
    for ((line, node), cs) in at {
        let pair = |into: CorridorId, out: CorridorId| ThroughPair {
            line,
            at: node.clone(),
            into,
            out,
        };
        match cs.as_slice() {
            [] | [_] => {}
            &[a, b] => out.push(pair(a, b)),
            _ => {
                let tangent = |c: CorridorId| {
                    t.corridor(c)
                        .map(|corridor| corridor.tangent_from(node, p.tangent_m))
                };
                for (i, &a) in cs.iter().enumerate() {
                    for &b in &cs[i + 1..] {
                        if let (Some(ta), Some(tb)) = (tangent(a), tangent(b))
                            && ta.dot(tb) < p.through_dot
                        {
                            out.push(pair(a, b));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Rule 9: picks each corridor's flip bit, heaviest constraints first.
fn orient(
    t: &Topology,
    shown: &[Vec<Line>],
    through: &[ThroughPair],
) -> (Vec<bool>, Vec<Violation>) {
    let mut weights: HashMap<(CorridorId, CorridorId, &Node, bool), f64> = HashMap::new();
    for tp in through {
        let (Some(into), Some(out)) = (t.corridor(tp.into), t.corridor(tp.out)) else {
            continue;
        };
        let odd = (into.v == tp.at) ^ (out.u == tp.at);
        let multi = shown[tp.into.index()].len() > 1 && shown[tp.out.index()].len() > 1;
        let weight = if multi {
            into.length_m().min(out.length_m())
        } else {
            SINGLE_LINE_WEIGHT
        };
        *weights.entry((tp.into, tp.out, &tp.at, odd)).or_default() += weight;
    }
    let mut constraints: Vec<_> = weights.into_iter().collect();
    constraints.sort_by(|(ka, wa), (kb, wb)| wb.total_cmp(wa).then_with(|| ka.cmp(kb)));
    let mut parity = ParityUnionFind::new(t.corridors().len());
    let mut violations = Vec::new();
    for ((into, out, at, odd), weight) in constraints {
        if !parity.union(into.index(), out.index(), odd) {
            violations.push(Violation {
                into,
                out,
                at: at.clone(),
                weight,
            });
        }
    }
    let flip = (0..t.corridors().len()).map(|c| parity.find(c).1).collect();
    (flip, violations)
}
