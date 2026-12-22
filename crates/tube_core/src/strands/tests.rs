//! Synthetic tests for side-by-side strands (design section 4, tests 1–23).
//!
//! Networks are laid out in metres east and north of a point in central London.

use std::collections::BTreeSet;
use std::f64::consts::PI;

use super::offset::{miter, offset_polyline, reversed_segments, unfold};
use super::plane::{from_m, to_m};
use super::{
    CorridorId, Layout, Node, Piece, SLOT_ORDER, StrandParams, Topology, Vec2, build_level,
    may_share, zoom_level,
};
use crate::{
    Edge, Geometry, LatLon, Line, Network, ScreenPx, Station, StationId, TrackPos, Viewport,
    point_along,
};

const BASE: LatLon = LatLon {
    lat: 51.5,
    lon: -0.12,
};

/// The point `east` metres east and `north` metres north of [`BASE`].
fn at(east: f64, north: f64) -> LatLon {
    from_m(to_m(BASE) + Vec2::new(east, -north))
}

fn sid(id: &str) -> StationId {
    StationId::new(id)
}

fn node(id: &str) -> Node {
    Node::Station(sid(id))
}

fn station(id: &str, (east, north): (f64, f64), lines: &[Line]) -> Station {
    let mut lines = lines.to_vec();
    lines.sort();
    Station {
        id: sid(id),
        name: id.to_owned(),
        pos: at(east, north),
        lines,
        hub: None,
    }
}

fn edge(line: Line, a: &str, b: &str, path: &[(f64, f64)]) -> Edge {
    Edge {
        line,
        a: sid(a),
        b: sid(b),
        path: path.iter().map(|&(e, n)| at(e, n)).collect(),
    }
}

/// A straight path from `a` to `b` with a point every 50 m.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "test paths are a few kilometres long"
)]
fn straight(a: (f64, f64), b: (f64, f64)) -> Vec<(f64, f64)> {
    let length = (b.0 - a.0).hypot(b.1 - a.1);
    let n = ((length / 50.0).ceil() as usize).max(1);
    (0..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        })
        .collect()
}

/// Joins path pieces, dropping each piece's first point after the first piece.
fn joined(pieces: &[Vec<(f64, f64)>]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for piece in pieces {
        let skip = usize::from(!out.is_empty());
        out.extend(piece.iter().skip(skip));
    }
    out
}

fn all_lines() -> BTreeSet<Line> {
    Line::ALL.into_iter().collect()
}

fn build(net: &Network) -> (Topology, Layout) {
    let p = StrandParams::default();
    let t = Topology::build(net, &p);
    let layout = Layout::new(&t, &all_lines(), &p);
    (t, layout)
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn assert_vec(v: Vec2, x: f64, y: f64, what: &str) {
    assert!(
        close(v.x, x, 1e-6) && close(v.y, y, 1e-6),
        "{what}: {v:?}, want ({x}, {y})"
    );
}

/// Rule 4 and test 14: consecutive pieces share a node, the first starts at `a`, the last ends
/// at `b`.
fn assert_routes_continuous(net: &Network, t: &Topology) {
    for (i, e) in net.edges().iter().enumerate() {
        let route = t.route(i);
        assert!(!route.is_empty(), "edge {i} has no route");
        let mut at_node = Node::Station(e.a.clone());
        for piece in route {
            let c = t.corridor(piece.corridor).expect("route corridor exists");
            assert_eq!(c.start(piece.forward), &at_node, "edge {i} breaks");
            at_node = c.end(piece.forward).clone();
        }
        assert_eq!(
            at_node,
            Node::Station(e.b.clone()),
            "edge {i} ends elsewhere"
        );
    }
}

/// Two stations 1 km apart, A west of B, with identical Circle and District curves.
fn two_lines() -> Network {
    let lines = [Line::Circle, Line::District];
    let path = straight((0.0, 0.0), (1000.0, 0.0));
    Network::new(
        vec![
            station("A", (0.0, 0.0), &lines),
            station("B", (1000.0, 0.0), &lines),
        ],
        vec![
            edge(Line::Circle, "A", "B", &path),
            edge(Line::District, "A", "B", &path),
        ],
    )
}

#[test]
fn perp_left_y_down() {
    assert_eq!(Vec2::new(1.0, 0.0).perp_left(), Vec2::new(0.0, -1.0));
}

#[test]
fn miter_east_to_south() {
    let (east, south) = (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0));
    let d = 3.0;
    let m = miter(east.perp_left(), south.perp_left(), d, 2.0);
    assert_vec(m, d, -d, "miter");
    assert!(close(m.length(), d * 2.0_f64.sqrt(), 1e-9));
}

#[test]
fn miter_cap() {
    let turn = 170.0_f64.to_radians();
    let incoming = Vec2::new(1.0, 0.0);
    let outgoing = Vec2::new(turn.cos(), turn.sin());
    let m = miter(incoming.perp_left(), outgoing.perp_left(), 3.0, 2.0);
    assert!(close(m.length(), 6.0, 1e-9), "length {}", m.length());
}

#[test]
fn unfold_removes_reversal() {
    // A hairpin with a 1 px middle segment, offset 6 px to its inside.
    let source = [
        Vec2::new(0.0, 0.0),
        Vec2::new(20.0, 0.0),
        Vec2::new(20.0, 1.0),
        Vec2::new(0.0, 1.0),
    ];
    let offset = offset_polyline(&source, -6.0, 2.0);
    assert!(
        reversed_segments(&source, &offset) > 0,
        "the test needs a fold"
    );
    let kept = unfold(&source, &offset);
    let pick = |pts: &[Vec2]| kept.iter().map(|&i| pts[i]).collect::<Vec<_>>();
    assert_eq!(reversed_segments(&pick(&source), &pick(&offset)), 0);
    assert_eq!((kept[0], kept[kept.len() - 1]), (0, 3));
}

#[test]
fn may_share_table() {
    assert!(may_share(Line::Circle, Line::District));
    assert!(!may_share(Line::Victoria, Line::Northern));
    assert!(may_share(Line::Metropolitan, Line::Jubilee));
    for line in Line::ALL {
        assert!(may_share(line, line));
    }
    assert!(may_share(Line::Lioness, Line::Bakerloo));
    assert!(may_share(Line::District, Line::Mildmay));
    assert!(!may_share(Line::Elizabeth, Line::Central));
    // Every line has a slot, so every line can host an express rider (rule 5).
    let slotted: BTreeSet<&Line> = SLOT_ORDER.iter().collect();
    assert_eq!(slotted.len(), SLOT_ORDER.len());
    assert_eq!(slotted, Line::ALL.iter().collect());
}

#[test]
fn two_lines_east_west() {
    // Rule 10: line i sits (i − (n−1)/2) × 4 px left of the drawn direction (A to B, east), so
    // the Circle (first in slot order) is 2 px right of east: south, +2 on a y-down screen.
    let net = two_lines();
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 1);
    let c = CorridorId::new(0);
    assert!(!layout.reversed(c));
    let level = build_level(&t, &layout, 14, &StrandParams::default());
    let circle = level.strand(c, Line::Circle).expect("circle strand");
    let district = level.strand(c, Line::District).expect("district strand");
    for v in circle {
        assert_vec(v.offset, 0.0, 2.0, "circle");
    }
    for v in district {
        assert_vec(v.offset, 0.0, -2.0, "district");
    }
}

#[test]
fn deep_lines_never_merge() {
    let lines = [Line::Northern, Line::Victoria];
    let path = straight((0.0, 0.0), (1000.0, 0.0));
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &lines),
            station("B", (1000.0, 0.0), &lines),
        ],
        vec![
            edge(Line::Victoria, "A", "B", &path),
            edge(Line::Northern, "A", "B", &path),
        ],
    );
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 2);
    for c in t.ids() {
        assert_eq!(t.lines(c).len(), 1);
        let line = *t.lines(c).first().expect("one line");
        assert_eq!(layout.slot(c, line), Some(0.0));
    }
}

#[test]
fn separate_tunnels_stay_apart() {
    // Lines that may share, 80 m apart over the middle half, converging only at the stations.
    let lines = [Line::Circle, Line::District];
    let bulge = joined(&[
        straight((0.0, 0.0), (250.0, 80.0)),
        straight((250.0, 80.0), (750.0, 80.0)),
        straight((750.0, 80.0), (1000.0, 0.0)),
    ]);
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &lines),
            station("B", (1000.0, 0.0), &lines),
        ],
        vec![
            edge(Line::Circle, "A", "B", &straight((0.0, 0.0), (1000.0, 0.0))),
            edge(Line::District, "A", "B", &bulge),
        ],
    );
    let (t, _) = build(&net);
    assert_eq!(t.corridors().len(), 2);
    assert!(t.report.splits.is_empty(), "{:?}", t.report.splits);
}

/// District on A–B–C–D, Piccadilly non-stop from A to D on a curve 5 m to the north.
fn express() -> Network {
    let both = [Line::District, Line::Piccadilly];
    let district = [Line::District];
    Network::new(
        vec![
            station("A", (0.0, 0.0), &both),
            station("B", (1000.0, 0.0), &district),
            station("C", (2000.0, 0.0), &district),
            station("D", (3000.0, 0.0), &both),
        ],
        vec![
            edge(
                Line::District,
                "A",
                "B",
                &straight((0.0, 0.0), (1000.0, 0.0)),
            ),
            edge(
                Line::District,
                "B",
                "C",
                &straight((1000.0, 0.0), (2000.0, 0.0)),
            ),
            edge(
                Line::District,
                "C",
                "D",
                &straight((2000.0, 0.0), (3000.0, 0.0)),
            ),
            edge(
                Line::Piccadilly,
                "A",
                "D",
                &straight((0.0, 5.0), (3000.0, 5.0)),
            ),
        ],
    )
}

#[test]
fn express_rider_splits() {
    let net = express();
    let (t, layout) = build(&net);
    assert_eq!(t.report.riders.len(), 1);
    let rider = &t.report.riders[0];
    assert_eq!(
        (rider.line, rider.host, rider.hops),
        (Line::Piccadilly, Line::District, 3)
    );
    let route = t.route(3);
    assert_eq!(route.len(), 3);
    let both: BTreeSet<Line> = [Line::District, Line::Piccadilly].into_iter().collect();
    for (piece, (a, b)) in route.iter().zip([("A", "B"), ("B", "C"), ("C", "D")]) {
        assert!(piece.forward);
        let c = t.corridor(piece.corridor).expect("exists");
        assert_eq!((&c.u, &c.v), (&node(a), &node(b)));
        assert_eq!(t.lines(piece.corridor), &both);
    }
    assert_routes_continuous(&net, &t);

    // Progress 0.5 along the Piccadilly's path lies on B–C.
    let level = build_level(&t, &layout, 14, &StrandParams::default());
    let path: Vec<ScreenPx> = level
        .route_path(&t, Line::Piccadilly, route)
        .expect("path")
        .iter()
        .map(|v| {
            let p = v.world_px(14.0);
            ScreenPx { x: p.x, y: p.y }
        })
        .collect();
    let mid = point_along(&path, 0.5);
    let x = |east: f64| crate::project(at(east, 0.0), 14.0).x;
    assert!(x(1000.0) < mid.x && mid.x < x(2000.0), "{mid:?}");
}

#[test]
fn rider_needs_both_ends_on_host() {
    // The Piccadilly runs on to E, which the District doesn't serve.
    let both = [Line::District, Line::Piccadilly];
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &both),
            station("B", (1000.0, 0.0), &[Line::District]),
            station("C", (2000.0, 0.0), &[Line::District]),
            station("E", (2000.0, 5.0), &[Line::Piccadilly]),
        ],
        vec![
            edge(
                Line::District,
                "A",
                "B",
                &straight((0.0, 0.0), (1000.0, 0.0)),
            ),
            edge(
                Line::District,
                "B",
                "C",
                &straight((1000.0, 0.0), (2000.0, 0.0)),
            ),
            edge(
                Line::Piccadilly,
                "A",
                "E",
                &straight((0.0, 5.0), (2000.0, 5.0)),
            ),
        ],
    );
    let (t, _) = build(&net);
    assert_eq!(t.report.riders, []);
    assert_eq!(t.route(2).len(), 1);
}

#[test]
fn rider_rejects_partial_cover() {
    // The Piccadilly runs 200 m away from the District for its middle third.
    let both = [Line::District, Line::Piccadilly];
    let district = [Line::District];
    let picc = joined(&[
        straight((0.0, 0.0), (900.0, 0.0)),
        straight((900.0, 0.0), (1000.0, 200.0)),
        straight((1000.0, 200.0), (2000.0, 200.0)),
        straight((2000.0, 200.0), (2100.0, 0.0)),
        straight((2100.0, 0.0), (3000.0, 0.0)),
    ]);
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &both),
            station("B", (1000.0, 0.0), &district),
            station("C", (2000.0, 0.0), &district),
            station("D", (3000.0, 0.0), &both),
        ],
        vec![
            edge(
                Line::District,
                "A",
                "B",
                &straight((0.0, 0.0), (1000.0, 0.0)),
            ),
            edge(
                Line::District,
                "B",
                "C",
                &straight((1000.0, 0.0), (2000.0, 0.0)),
            ),
            edge(
                Line::District,
                "C",
                "D",
                &straight((2000.0, 0.0), (3000.0, 0.0)),
            ),
            edge(Line::Piccadilly, "A", "D", &picc),
        ],
    );
    let (t, _) = build(&net);
    assert_eq!(t.report.riders, []);
}

#[test]
fn rider_monotonic() {
    // The District calls at C before B, so the stations fall on the Piccadilly out of order.
    let both = [Line::District, Line::Piccadilly];
    let district = [Line::District];
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &both),
            station("B", (1000.0, 0.0), &district),
            station("C", (2000.0, 0.0), &district),
            station("D", (3000.0, 0.0), &both),
        ],
        vec![
            edge(
                Line::District,
                "A",
                "C",
                &straight((0.0, 0.0), (2000.0, 0.0)),
            ),
            edge(
                Line::District,
                "C",
                "B",
                &straight((2000.0, 0.0), (1000.0, 0.0)),
            ),
            edge(
                Line::District,
                "B",
                "D",
                &straight((1000.0, 0.0), (3000.0, 0.0)),
            ),
            edge(
                Line::Piccadilly,
                "A",
                "D",
                &straight((0.0, 5.0), (3000.0, 5.0)),
            ),
        ],
    );
    let (t, _) = build(&net);
    assert_eq!(t.report.riders, []);
}

/// From S, `first` runs east and `second` along it for 400 m, then turns 30° south.
fn y_tail(first: Line, second: Line) -> Network {
    let turn = 30.0_f64.to_radians();
    let y_end = (400.0 + 1000.0 * turn.cos(), -1000.0 * turn.sin());
    let shared = straight((0.0, 0.0), (400.0, 0.0));
    Network::new(
        vec![
            station("S", (0.0, 0.0), &[first, second]),
            station("X", (1400.0, 0.0), &[first]),
            station("Y", y_end, &[second]),
        ],
        vec![
            edge(first, "S", "X", &straight((0.0, 0.0), (1400.0, 0.0))),
            edge(
                second,
                "S",
                "Y",
                &joined(&[shared, straight((400.0, 0.0), y_end)]),
            ),
        ],
    )
}

/// Checks a two-edge Y-tail split into S–J plus one tail each, and returns S–J.
fn assert_one_split(net: &Network, t: &Topology) -> CorridorId {
    assert_eq!(t.report.splits.len(), 1, "{:?}", t.report.splits);
    let split = &t.report.splits[0];
    assert_eq!(split.at, node("S"));
    let (first, second) = (t.route(0), t.route(1));
    assert_eq!((first.len(), second.len()), (2, 2));
    assert_eq!(first[0], second[0]);
    assert_ne!(first[1].corridor, second[1].corridor);
    let shared = t.corridor(first[0].corridor).expect("exists");
    assert!(
        (400.0..=460.0).contains(&shared.length_m()),
        "J is {} m out",
        shared.length_m()
    );
    assert_routes_continuous(net, t);
    first[0].corridor
}

#[test]
fn y_tail_splits_at_divergence() {
    let net = y_tail(Line::Circle, Line::District);
    let (t, _) = build(&net);
    let shared = assert_one_split(&net, &t);
    let both: BTreeSet<Line> = [Line::Circle, Line::District].into_iter().collect();
    assert_eq!(t.lines(shared), &both);
    assert_eq!(t.corridors().len(), 3);
}

#[test]
fn y_tail_ignores_short_convergence() {
    // Together for the first 60 m out of S, then at right angles.
    let lines = [Line::Circle, Line::District];
    let net = Network::new(
        vec![
            station("S", (0.0, 0.0), &lines),
            station("X", (1000.0, 0.0), &[Line::Circle]),
            station("Y", (60.0, 1000.0), &[Line::District]),
        ],
        vec![
            edge(Line::Circle, "S", "X", &straight((0.0, 0.0), (1000.0, 0.0))),
            edge(
                Line::District,
                "S",
                "Y",
                &joined(&[
                    straight((0.0, 0.0), (60.0, 0.0)),
                    straight((60.0, 0.0), (60.0, 1000.0)),
                ]),
            ),
        ],
    );
    let (t, _) = build(&net);
    assert!(t.report.splits.is_empty(), "{:?}", t.report.splits);
    assert_eq!(t.corridors().len(), 2);
}

#[test]
fn y_tail_same_line_branches() {
    let net = y_tail(Line::Central, Line::Central);
    let (t, _) = build(&net);
    let shared = assert_one_split(&net, &t);
    let central: BTreeSet<Line> = [Line::Central].into_iter().collect();
    assert_eq!(t.lines(shared), &central);
}

#[test]
fn routes_continuous() {
    // Riders and tails together: the express network plus a District branch leaving D with
    // the main line for 400 m.
    let both = [Line::District, Line::Piccadilly];
    let turn = 30.0_f64.to_radians();
    let y_end = (3400.0 + 1000.0 * turn.cos(), -1000.0 * turn.sin());
    let mut stations = express().stations().to_vec();
    stations.push(station("X", (4400.0, 0.0), &both));
    stations.push(station("Y", y_end, &[Line::District]));
    let mut edges = express().edges().to_vec();
    edges.push(edge(
        Line::Piccadilly,
        "D",
        "X",
        &straight((3000.0, 0.0), (4400.0, 0.0)),
    ));
    edges.push(edge(
        Line::District,
        "D",
        "Y",
        &joined(&[
            straight((3000.0, 0.0), (3400.0, 0.0)),
            straight((3400.0, 0.0), y_end),
        ]),
    ));
    let net = Network::new(stations, edges);
    let (t, _) = build(&net);
    assert_eq!(t.report.riders.len(), 1);
    assert_eq!(t.report.splits.len(), 1);
    assert_routes_continuous(&net, &t);
}

/// Circle and District through stations a, b, c, d in that order, 1 km apart, with ids chosen
/// so the corridors are stored a→b, c→b and c→d.
fn run_of_three() -> Network {
    let lines = [Line::Circle, Line::District];
    let (sa, sb, sc, sd) = ("A", "C", "B", "D");
    let x = |k: f64| (1000.0 * k, 0.0);
    let mut edges = Vec::new();
    for line in lines {
        edges.push(edge(line, sa, sb, &straight(x(0.0), x(1.0))));
        edges.push(edge(line, sb, sc, &straight(x(1.0), x(2.0))));
        edges.push(edge(line, sc, sd, &straight(x(2.0), x(3.0))));
    }
    Network::new(
        vec![
            station(sa, x(0.0), &lines),
            station(sb, x(1.0), &lines),
            station(sc, x(2.0), &lines),
            station(sd, x(3.0), &lines),
        ],
        edges,
    )
}

#[test]
fn side_kept_along_run() {
    let net = run_of_three();
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 3);
    assert_eq!(layout.violations, []);
    assert_eq!(layout.side_flips(&t), []);
    // Travelling a→d, the Circle's offset relative to travel keeps its sign.
    let signs: BTreeSet<bool> = [0, 1, 2]
        .into_iter()
        .map(|edge| {
            let piece = t.route(edge)[0];
            let drawn_with_travel = piece.forward != layout.reversed(piece.corridor);
            let slot = layout.slot(piece.corridor, Line::Circle).expect("slot");
            (slot > 0.0) == drawn_with_travel
        })
        .collect();
    assert_eq!(signs.len(), 1);
}

#[test]
fn orientation_loop_consistent() {
    let lines = [Line::Circle, Line::HammersmithCity];
    let ids = ["P", "K", "M", "A", "Q", "D"];
    let corner = |k: usize| {
        #[expect(clippy::cast_precision_loss, reason = "k < 6")]
        let angle = k as f64 * PI / 3.0;
        (1000.0 * angle.cos(), 1000.0 * angle.sin())
    };
    let stations = (0..6).map(|k| station(ids[k], corner(k), &lines)).collect();
    let mut edges = Vec::new();
    for line in lines {
        for k in 0..6 {
            let next = (k + 1) % 6;
            edges.push(edge(
                line,
                ids[k],
                ids[next],
                &straight(corner(k), corner(next)),
            ));
        }
    }
    let net = Network::new(stations, edges);
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 6);
    assert!(layout.violations.is_empty(), "{:?}", layout.violations);
    assert_eq!(layout.side_flips(&t), []);
}

#[test]
fn side_flip_sabotage() {
    let net = run_of_three();
    let (t, mut layout) = build(&net);
    // The a→b corridor only meets the run at b, so negating its Circle slot flips one pair.
    let first = t.route(0)[0].corridor;
    let slot = layout.slots[first.index()]
        .get_mut(&Line::Circle)
        .expect("circle slot");
    *slot = -*slot;
    let flips = layout.side_flips(&t);
    assert_eq!(flips.len(), 1, "{flips:?}");
    assert_eq!(flips[0].line, Line::Circle);
    assert_eq!(flips[0].at, node("C"));
    assert!(flips[0].into == first || flips[0].out == first);
}

#[test]
fn hiding_rebalances() {
    let net = two_lines();
    let p = StrandParams::default();
    let t = Topology::build(&net, &p);
    let visible: BTreeSet<Line> = [Line::District].into_iter().collect();
    let layout = Layout::new(&t, &visible, &p);
    let c = CorridorId::new(0);
    assert_eq!(layout.slot(c, Line::District), Some(0.0));
    assert_eq!(layout.slot(c, Line::Circle), None);
}

#[test]
fn zoom_independent() {
    assert_eq!(zoom_level(11.0), 11);
    assert_eq!(zoom_level(11.7), 11);
    assert_eq!(zoom_level(9.0), 10);
    assert_eq!(zoom_level(18.0), 17);
    let net = two_lines();
    let (t, layout) = build(&net);
    let c = CorridorId::new(0);
    for level in [11, 15] {
        let strands = build_level(&t, &layout, level, &StrandParams::default());
        let circle = strands.strand(c, Line::Circle).expect("circle");
        let district = strands.strand(c, Line::District).expect("district");
        let gap = (circle[0].offset - district[0].offset).length();
        assert!(close(gap, 4.0, 1e-9), "z{level}: {gap}");
    }
}

/// Like [`y_tail`], but every curve wiggles, so each keeps several vertices when simplified.
fn wiggly_y_tail() -> Network {
    let wiggle = |x: f64| 10.0 * (2.0 * PI * x / 200.0).sin();
    let turn = 30.0_f64.to_radians();
    let shared: Vec<(f64, f64)> = (0..=20)
        .map(|k| f64::from(k) * 20.0)
        .map(|x| (x, wiggle(x)))
        .collect();
    let east: Vec<(f64, f64)> = (20..=70)
        .map(|k| f64::from(k) * 20.0)
        .map(|x| (x, wiggle(x)))
        .collect();
    let south: Vec<(f64, f64)> = (0..=50)
        .map(|k| {
            let s = f64::from(k) * 20.0;
            let side = 0.3 * wiggle(s);
            (
                400.0 + s * turn.cos() + side * turn.sin(),
                -s * turn.sin() + side * turn.cos(),
            )
        })
        .collect();
    let y_end = *south.last().expect("points");
    let x_end = *east.last().expect("points");
    let lines = [Line::Circle, Line::District];
    Network::new(
        vec![
            station("S", (0.0, 0.0), &lines),
            station("X", x_end, &[Line::Circle]),
            station("Y", y_end, &[Line::District]),
        ],
        vec![
            edge(Line::Circle, "S", "X", &joined(&[shared.clone(), east])),
            edge(Line::District, "S", "Y", &joined(&[shared, south])),
        ],
    )
}

#[test]
fn junction_join_is_diagonal() {
    let net = wiggly_y_tail();
    let (t, layout) = build(&net);
    assert_eq!(t.report.splits.len(), 1, "{:?}", t.report.splits);
    let level = build_level(&t, &layout, 15, &StrandParams::default());
    let route = t.route(0);
    assert_eq!(route.len(), 2);
    let pieces: Vec<Vec<_>> = route
        .iter()
        .map(|piece| {
            let mut strand = level
                .strand(piece.corridor, Line::Circle)
                .expect("strand")
                .to_vec();
            if piece.forward == layout.reversed(piece.corridor) {
                strand.reverse();
            }
            strand
        })
        .collect();
    assert!(pieces.iter().all(|p| p.len() > 2), "needs curved pieces");
    let junction = pieces[0].last().expect("points").pos;
    assert_eq!(pieces[1][0].pos, junction);
    assert_ne!(
        pieces[0].last().map(|v| v.offset),
        Some(pieces[1][0].offset)
    );
    let path = level.route_path(&t, Line::Circle, route).expect("path");
    assert_eq!(path.len(), pieces[0].len() + pieces[1].len() - 2);
    assert!(path.iter().all(|v| v.pos != junction));
}

#[test]
fn capsule_spans_stopping_lines() {
    // The Metropolitan runs non-stop from A to C on the Circle and District, through B.
    let all = [Line::Circle, Line::District, Line::Metropolitan];
    let stopping = [Line::Circle, Line::District];
    let mut edges = Vec::new();
    for line in stopping {
        edges.push(edge(line, "A", "B", &straight((0.0, 0.0), (1000.0, 0.0))));
        edges.push(edge(
            line,
            "B",
            "C",
            &straight((1000.0, 0.0), (2000.0, 0.0)),
        ));
    }
    edges.push(edge(
        Line::Metropolitan,
        "A",
        "C",
        &straight((0.0, 3.0), (2000.0, 3.0)),
    ));
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &all),
            station("B", (1000.0, 0.0), &stopping),
            station("C", (2000.0, 0.0), &all),
        ],
        edges,
    );
    let p = StrandParams::default();
    let (t, layout) = build(&net);
    assert_eq!(t.report.riders.len(), 1);
    let route = t.route(4);
    assert!(
        route
            .iter()
            .all(|piece: &Piece| t.lines(piece.corridor).len() == 3)
    );
    let level = build_level(&t, &layout, 14, &p);
    let b = net.station(&sid("B")).expect("B");
    let capsule = level.capsule(&t, b).expect("capsule");
    let length = (capsule.to - capsule.from).length();
    assert!(close(length, p.spacing_px, 1e-6), "length {length}");
}

// --- Through `Geometry` (tests 5, 20 and 23) ---

/// A viewport centred on [`BASE`] at `zoom`.
fn viewport(zoom: f64) -> Viewport {
    Viewport {
        center: BASE,
        zoom,
        width: 800.0,
        height: 600.0,
    }
}

#[test]
fn single_line_no_offset() {
    // A gentle S-bend, so the path keeps several vertices when simplified.
    let path: Vec<(f64, f64)> = (0..=40)
        .map(|k| {
            let x = f64::from(k) * 50.0;
            (x, 60.0 * (2.0 * PI * x / 2000.0).sin())
        })
        .collect();
    let end = *path.last().expect("points");
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &[Line::Victoria]),
            station("B", end, &[Line::Victoria]),
        ],
        vec![edge(Line::Victoria, "A", "B", &path)],
    );
    let geometry = Geometry::new(net.clone());
    let (t, layout) = build(&net);
    assert_eq!(layout.slot(CorridorId::new(0), Line::Victoria), Some(0.0));
    let vp = viewport(15.0);
    let drawn = geometry.screen_path(Line::Victoria, &sid("A"), &sid("B"), &vp);
    assert!(drawn.len() > 2, "{drawn:?}");
    let plain: Vec<ScreenPx> = t.corridors()[0]
        .rep
        .iter()
        .map(|&ll| vp.to_screen(ll))
        .collect();
    for p in &drawn {
        assert!(plain.contains(p), "{p:?} is not on the plain projection");
    }
    assert_eq!(drawn.first(), plain.first());
    assert_eq!(drawn.last(), plain.last());
}

#[test]
fn pan_no_jitter() {
    let geometry = Geometry::new(wiggly_y_tail());
    for zoom in [12.0, 14.6] {
        let mut vp = viewport(zoom);
        let before = geometry.screen_path(Line::Circle, &sid("S"), &sid("X"), &vp);
        assert!(before.len() > 2);
        let (dx, dy) = (37.25, -12.5);
        vp.pan_by(dx, dy);
        let after = geometry.screen_path(Line::Circle, &sid("S"), &sid("X"), &vp);
        assert_eq!(before.len(), after.len());
        for (b, a) in before.iter().zip(&after) {
            assert!(
                close(a.x, b.x + dx, 1e-9) && close(a.y, b.y + dy, 1e-9),
                "z{zoom}: {b:?} → {a:?}"
            );
        }
    }
}

#[test]
fn train_on_strand() {
    let geometry = Geometry::new(two_lines());
    // Whole and fractional zooms: the spacing is the same at both.
    for zoom in [14.0, 14.5] {
        let vp = viewport(zoom);
        let at = |line: Line| {
            let pos = TrackPos {
                line,
                from: sid("A"),
                to: sid("B"),
                progress: 0.5,
            };
            geometry.position(&pos, &vp).expect("placed")
        };
        let (circle, district) = (at(Line::Circle), at(Line::District));
        let gap = (circle.x - district.x).hypot(circle.y - district.y);
        assert!(close(gap, 4.0, 0.5), "z{zoom}: {gap}");
        // Travelling the other way, a train still rides its own line's strand.
        let back = geometry
            .position(
                &TrackPos {
                    line: Line::Circle,
                    from: sid("B"),
                    to: sid("A"),
                    progress: 0.5,
                },
                &vp,
            )
            .expect("placed");
        assert!(close(back.x, circle.x, 1e-9) && close(back.y, circle.y, 1e-9));
    }
}

#[test]
fn geometry_strands_and_capsules() {
    let geometry = Geometry::new(two_lines());
    let vp = viewport(14.0);
    let strands: Vec<(Line, Vec<ScreenPx>)> = geometry.strands(&vp).collect();
    let lines: Vec<Line> = strands.iter().map(|(l, _)| *l).collect();
    assert_eq!(lines, vec![Line::Circle, Line::District]);
    // The Circle strand is the Circle's screen path, possibly the other way round.
    let mut circle = geometry.screen_path(Line::Circle, &sid("A"), &sid("B"), &vp);
    if circle.first() != strands[0].1.first() {
        circle.reverse();
    }
    assert_eq!(circle, strands[0].1);
    let (from, to) = geometry.capsule(&sid("A"), &vp).expect("capsule");
    let length = (to.x - from.x).hypot(to.y - from.y);
    assert!(close(length, 4.0, 1e-6), "{length}");
    assert!(geometry.capsule(&sid("nowhere"), &vp).is_none());
}

#[test]
fn geometry_set_visible_rebalances() {
    let mut geometry = Geometry::new(two_lines());
    let vp = viewport(14.0);
    geometry.set_visible(&[Line::District].into_iter().collect());
    assert!(
        geometry
            .screen_path(Line::Circle, &sid("A"), &sid("B"), &vp)
            .is_empty(),
        "hidden lines have no path"
    );
    let district = geometry.screen_path(Line::District, &sid("A"), &sid("B"), &vp);
    let a = vp.to_screen(at(0.0, 0.0));
    assert!(close(district[0].x, a.x, 1e-9) && close(district[0].y, a.y, 1e-9));
    assert_eq!(geometry.strands(&vp).count(), 1);
    let (from, to) = geometry.capsule(&sid("A"), &vp).expect("capsule");
    assert!(close(from.x, to.x, 1e-9) && close(from.y, to.y, 1e-9));
    geometry.set_visible(&BTreeSet::new());
    assert_eq!(geometry.strands(&vp).count(), 0);
    assert!(geometry.capsule(&sid("A"), &vp).is_none());
}

#[test]
fn borrowed_track_on_hidden_line_rides_a_visible_one() {
    let mut geometry = Geometry::new(two_lines());
    let vp = viewport(14.0);
    let pos = |line: Line| TrackPos {
        line,
        from: sid("A"),
        to: sid("B"),
        progress: 0.25,
    };
    geometry.set_visible(&[Line::District].into_iter().collect());
    // A train placed on a Circle edge (TfL's line or a fallback) while Circle is hidden is drawn
    // on the District strand between the same stations.
    let borrowed = geometry.position(&pos(Line::Circle), &vp).expect("placed");
    let own = geometry
        .position(&pos(Line::District), &vp)
        .expect("placed");
    assert_eq!(borrowed, own);
    // No visible line joins A and B: nowhere to draw it.
    geometry.set_visible(&[Line::Victoria].into_iter().collect());
    assert!(geometry.position(&pos(Line::Circle), &vp).is_none());
    geometry.set_visible(&BTreeSet::new());
    assert!(geometry.position(&pos(Line::Circle), &vp).is_none());
}

// --- Review follow-ups ---

/// `line`'s raw strand on each piece of `route`, oriented along the route.
fn route_pieces(
    level: &super::StrandLevel,
    layout: &Layout,
    route: &[Piece],
    line: Line,
) -> Vec<Vec<super::StrandVertex>> {
    route
        .iter()
        .map(|piece| {
            let mut strand = level.strand(piece.corridor, line).expect("strand").to_vec();
            if piece.forward == layout.reversed(piece.corridor) {
                strand.reverse();
            }
            strand
        })
        .collect()
}

/// Every drawn strand end of `line` at a virtual junction, in world pixels.
fn drawn_junction_ends(
    level: &super::StrandLevel,
    t: &Topology,
    layout: &Layout,
    line: Line,
) -> Vec<Vec2> {
    let zoom = f64::from(level.level());
    let mut ends = Vec::new();
    for (c, l, strand) in level.strands() {
        if l != line {
            continue;
        }
        let corridor = t.corridor(c).expect("exists");
        let forward = !layout.reversed(c);
        let (Some(first), Some(last)) = (strand.first(), strand.last()) else {
            continue;
        };
        for (node, end) in [
            (corridor.start(forward), first),
            (corridor.end(forward), last),
        ] {
            if matches!(node, Node::Junction(_)) {
                ends.push(end.world_px(zoom));
            }
        }
    }
    ends
}

#[test]
fn junction_join_is_drawn() {
    // Rule 12 on the map itself: the two Circle strands meeting at J are joined by the same
    // diagonal the train takes, so the drawn ends meet.
    let net = wiggly_y_tail();
    let (t, layout) = build(&net);
    let level = build_level(&t, &layout, 15, &StrandParams::default());
    let ends = drawn_junction_ends(&level, &t, &layout, Line::Circle);
    assert_eq!(ends.len(), 2);
    assert!((ends[0] - ends[1]).length() < 1e-9, "{ends:?}");
    // The train's path is the drawn polyline.
    let path = level
        .route_path(&t, Line::Circle, t.route(0))
        .expect("path");
    let drawn: Vec<Vec2> = path.iter().map(|v| v.world_px(15.0)).collect();
    for (c, line, strand) in level.strands() {
        if line != Line::Circle {
            continue;
        }
        for v in strand {
            let p = v.world_px(15.0);
            assert!(
                drawn.iter().any(|q| (*q - p).length() < 1e-9),
                "{c:?}: {p:?} is not on the train's path"
            );
        }
    }
}

#[test]
fn junction_join_short_pieces() {
    // Straight curves simplify to 2 vertices per piece. The slot still changes at J as one
    // diagonal: no vertex at J, no sideways step, and the station ends stay put.
    let net = y_tail(Line::Circle, Line::District);
    let (t, layout) = build(&net);
    assert_eq!(t.report.splits.len(), 1);
    let level = build_level(&t, &layout, 15, &StrandParams::default());
    for (edge, line) in [(0, Line::Circle), (1, Line::District)] {
        let route = t.route(edge);
        let pieces = route_pieces(&level, &layout, route, line);
        assert_eq!(pieces[0].len(), 2, "{line}: the shared piece is straight");
        let junction = pieces[0][1].pos;
        assert_ne!(pieces[0][1].offset, pieces[1][0].offset, "{line}");
        let path = level.route_path(&t, line, route).expect("path");
        assert!(path.iter().all(|v| v.pos != junction), "{line}: {path:?}");
        assert_eq!(path.first(), pieces[0].first(), "{line}");
        assert_eq!(path.last(), pieces[1].last(), "{line}");
        let ends = drawn_junction_ends(&level, &t, &layout, line);
        assert_eq!(ends.len(), 2, "{line}");
        assert!((ends[0] - ends[1]).length() < 1e-9, "{line}: {ends:?}");
    }
}

#[test]
fn junction_join_keeps_meeting_ends() {
    // With the District hidden the Circle sits at offset 0 on both sides of J: the ends meet,
    // so the junction vertex is a real curve vertex and stays, once.
    let net = wiggly_y_tail();
    let p = StrandParams::default();
    let t = Topology::build(&net, &p);
    let layout = Layout::new(&t, &[Line::Circle].into_iter().collect(), &p);
    let level = build_level(&t, &layout, 15, &p);
    let route = t.route(0);
    let pieces = route_pieces(&level, &layout, route, Line::Circle);
    assert!(pieces.iter().all(|p| p.len() > 2), "needs curved pieces");
    let junction = pieces[0].last().expect("points").pos;
    let path = level.route_path(&t, Line::Circle, route).expect("path");
    assert_eq!(path.len(), pieces[0].len() + pieces[1].len() - 1);
    assert_eq!(path.iter().filter(|v| v.pos == junction).count(), 1);
}

#[test]
fn build_level_unfolds_hairpin() {
    // Rule 11 through `build_level`: a hairpin about 1.3 px wide at z12, where the inner strand
    // would fold back on itself.
    let lines = [Line::Circle, Line::District];
    let path = joined(&[
        straight((0.0, 0.0), (1000.0, 0.0)),
        straight((1000.0, 0.0), (1000.0, 30.0)),
        straight((1000.0, 30.0), (0.0, 30.0)),
    ]);
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &lines),
            station("B", (0.0, 30.0), &lines),
        ],
        vec![
            edge(Line::Circle, "A", "B", &path),
            edge(Line::District, "A", "B", &path),
        ],
    );
    let p = StrandParams::default();
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 1);
    let c = CorridorId::new(0);
    let level = build_level(&t, &layout, 12, &p);
    let mut folds = 0;
    for line in lines {
        let mut rep = t.corridors()[0].rep.clone();
        if layout.reversed(c) {
            rep.reverse();
        }
        let world: Vec<crate::WorldPx> = rep.iter().map(|&ll| crate::project(ll, 12.0)).collect();
        let kept: Vec<Vec2> = crate::simplify(&world, p.dp_px)
            .into_iter()
            .map(|i| Vec2::from(world[i]))
            .collect();
        let d = layout.slot(c, line).expect("slot");
        folds += reversed_segments(&kept, &offset_polyline(&kept, d, p.miter_max));
        let strand = level.strand(c, line).expect("strand");
        let source: Vec<Vec2> = strand
            .iter()
            .map(|v| Vec2::from(crate::project(v.pos, 12.0)))
            .collect();
        let drawn: Vec<Vec2> = strand.iter().map(|v| v.world_px(12.0)).collect();
        assert_eq!(reversed_segments(&source, &drawn), 0, "{line}");
    }
    assert!(folds > 0, "the test needs a fold");
}

#[test]
fn rider_rejects_far_station() {
    // Rule 5: B lies about 95 m off the Piccadilly's curve. The District reaches it in a short
    // spike, so the two curves still run together for over 90 % of their length.
    let mut net_stations = express().stations().to_vec();
    net_stations[1] = station("B", (1000.0, 100.0), &[Line::District]);
    let mut edges = express().edges().to_vec();
    edges[0] = edge(
        Line::District,
        "A",
        "B",
        &joined(&[
            straight((0.0, 0.0), (950.0, 0.0)),
            straight((950.0, 0.0), (1000.0, 100.0)),
        ]),
    );
    edges[1] = edge(
        Line::District,
        "B",
        "C",
        &joined(&[
            straight((1000.0, 100.0), (1050.0, 0.0)),
            straight((1050.0, 0.0), (2000.0, 0.0)),
        ]),
    );
    let net = Network::new(net_stations, edges);
    let (t, _) = build(&net);
    assert_eq!(t.report.riders, []);
}

#[test]
fn tail_whole_run_to_station_left_alone() {
    // Rule 7: the District covers all of the Circle's S–X, and X is a station the District
    // doesn't call at. That's a rider question, so nothing is split.
    let turn = 30.0_f64.to_radians();
    let y_end = (400.0 + 600.0 * turn.cos(), -600.0 * turn.sin());
    let net = Network::new(
        vec![
            station("S", (0.0, 0.0), &[Line::Circle, Line::District]),
            station("X", (400.0, 0.0), &[Line::Circle]),
            station("Y", y_end, &[Line::District]),
        ],
        vec![
            edge(Line::Circle, "S", "X", &straight((0.0, 0.0), (400.0, 0.0))),
            edge(
                Line::District,
                "S",
                "Y",
                &joined(&[
                    straight((0.0, 0.0), (400.0, 0.0)),
                    straight((400.0, 0.0), y_end),
                ]),
            ),
        ],
    );
    let (t, _) = build(&net);
    assert!(t.report.splits.is_empty(), "{:?}", t.report.splits);
    assert!(t.report.covers.is_empty(), "{:?}", t.report.covers);
    assert_routes_continuous(&net, &t);
}

#[test]
fn offset_ignores_zero_length_segments() {
    // A repeated point has no direction: it takes its neighbour's, so a straight line offsets
    // straight, whichever side the repeat is on.
    let ends_at = |points: &[Vec2]| super::offset::offset_vectors(points, 2.0, 3.0);
    let doubled_start = [
        Vec2::new(0.0, 0.0),
        Vec2::new(0.0, 0.0),
        Vec2::new(10.0, 0.0),
    ];
    let doubled_end = [
        Vec2::new(0.0, 0.0),
        Vec2::new(10.0, 0.0),
        Vec2::new(10.0, 0.0),
    ];
    for points in [doubled_start, doubled_end] {
        for v in ends_at(&points) {
            assert_vec(v, 0.0, -2.0, "offset");
        }
    }
    let still = [Vec2::new(5.0, 5.0), Vec2::new(5.0, 5.0)];
    for v in ends_at(&still) {
        assert_vec(v, 0.0, 0.0, "no direction");
    }
}

#[test]
fn capsule_with_other_topology() {
    // A topology the level wasn't built from gives no capsule rather than a panic.
    let small = two_lines();
    let (t, layout) = build(&small);
    let level = build_level(&t, &layout, 14, &StrandParams::default());
    let net = express();
    let (other, _) = build(&net);
    assert!(other.corridors().len() > t.corridors().len());
    for s in net.stations() {
        let _ = level.capsule(&other, s);
    }
    for i in 0..net.edges().len() {
        let _ = level.route_path(&other, Line::District, other.route(i));
    }
}

#[test]
fn slots_in_slot_order() {
    let lines = [Line::Circle, Line::HammersmithCity, Line::Metropolitan];
    let path = straight((0.0, 0.0), (1000.0, 0.0));
    let net = Network::new(
        vec![
            station("A", (0.0, 0.0), &lines),
            station("B", (1000.0, 0.0), &lines),
        ],
        lines.iter().map(|&l| edge(l, "A", "B", &path)).collect(),
    );
    let (t, layout) = build(&net);
    assert_eq!(t.corridors().len(), 1);
    let order: Vec<Line> = layout.slots(CorridorId::new(0)).map(|(l, _)| l).collect();
    assert_eq!(
        order,
        [Line::Metropolitan, Line::HammersmithCity, Line::Circle]
    );
}

// --- M8: the capsule axis that station names are placed along ---

#[test]
fn capsule_axis_is_main_corridor_normal() {
    // An east–west line: the axis is the normal of the main corridor, north or south, a unit
    // vector, and the capsule's ends lie on it.
    let net = two_lines();
    let (t, layout) = build(&net);
    let level = build_level(&t, &layout, 14, &StrandParams::default());
    let a = net.station(&sid("A")).expect("A");
    let capsule = level.capsule(&t, a).expect("capsule");
    assert!(
        close(capsule.axis.length(), 1.0, 1e-9),
        "{:?}",
        capsule.axis
    );
    assert!(close(capsule.axis.x, 0.0, 1e-6), "{:?}", capsule.axis);
    for end in [capsule.from, capsule.to] {
        assert!(close(end.cross(capsule.axis), 0.0, 1e-9), "{end:?}");
    }
}

#[test]
fn dot_capsule_has_axis() {
    // One line stops: the capsule is a dot (from == to), but it still has a unit axis.
    let mut geometry = Geometry::new(two_lines());
    geometry.set_visible(&[Line::District].into_iter().collect());
    let net = geometry.network();
    let (t, layout) = (geometry.topology(), geometry.layout());
    let level = build_level(t, layout, 15, &StrandParams::default());
    let capsule = level
        .capsule(t, net.station(&sid("B")).expect("B"))
        .expect("capsule");
    assert_eq!(capsule.from, capsule.to);
    assert!(
        close(capsule.axis.length(), 1.0, 1e-9),
        "{:?}",
        capsule.axis
    );
    assert!(close(capsule.axis.x, 0.0, 1e-6), "{:?}", capsule.axis);
}
