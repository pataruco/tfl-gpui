//! Side-by-side strands (M7) on the committed `data/network.json` (design section 4, data tests).
//!
//! Expected facts came from the Python prototype re-run on the Tube-only data: 344 live corridors,
//! 81 of them multi-line, 4 express riders, 29 virtual junctions, 7 skipped orientation
//! constraints, and 3.62 % overlap at z14. M12 added the Elizabeth line and the Overground:
//! 154 more corridors, 13 more multi-line ones (the Lioness with the Bakerloo, the Mildmay with
//! the District) and 12 more junctions, all on the new lines; the Tube's riders, junctions and
//! violations are unchanged. M12b added the DLR: 53 more corridors, all its own, 6 more junctions
//! (where its branches part at Canning Town, Poplar, Westferry and Shadwell), 1 covered corridor
//! (Westferry) and 1 more violation, between two DLR-only corridors.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use tube_core::strands::offset::{reversed_segments, self_crossings};
use tube_core::strands::{Node, StrandLevel, Vec2};
use tube_core::{
    Geometry, Layout, Line, MAX_ZOOM, MIN_ZOOM, Mode, Network, ScreenPx, StationId, StrandParams,
    Topology, Viewport, build_level, project,
};

struct Data {
    network: Network,
    topology: Topology,
    layout: Layout,
    levels: Vec<StrandLevel>,
}

fn load() -> Network {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json loads")
}

fn levels() -> impl Iterator<Item = u8> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "zoom limits are small whole numbers"
    )]
    let (min, max) = (MIN_ZOOM as u8, MAX_ZOOM as u8);
    min..=max
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    let network = load();
    let p = StrandParams::default();
    let topology = Topology::build(&network, &p);
    let layout = Layout::new(&topology, &Line::ALL.into_iter().collect(), &p);
    let levels = levels()
        .map(|z| build_level(&topology, &layout, z, &p))
        .collect();
    Data {
        network,
        topology,
        layout,
        levels,
    }
});

fn level(z: u8) -> &'static StrandLevel {
    let first = DATA.levels[0].level();
    &DATA.levels[usize::from(z - first)]
}

fn id(name: &str) -> StationId {
    DATA.network
        .stations()
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no station named {name}"))
        .id
        .clone()
}

fn name(node: &Node) -> String {
    match node {
        Node::Station(id) => DATA
            .network
            .station(id)
            .map_or_else(|| id.to_string(), |s| s.name.clone()),
        Node::Junction(j) => format!("J{j}"),
    }
}

fn set(lines: &[Line]) -> BTreeSet<Line> {
    lines.iter().copied().collect()
}

/// The lines on every corridor of `line`'s route from `a` to `b`.
fn route_lines(line: Line, a: &str, b: &str) -> Vec<BTreeSet<Line>> {
    let (edge, _) = DATA
        .network
        .find_edge(line, &id(a), &id(b))
        .unwrap_or_else(|| panic!("no {line} edge {a} – {b}"));
    DATA.topology
        .route(edge)
        .iter()
        .map(|piece| DATA.topology.lines(piece.corridor).clone())
        .collect()
}

#[test]
fn structure_matches_prototype() {
    let t = &DATA.topology;
    let multi = t.ids().filter(|&c| t.lines(c).len() > 1).count();
    let junctions = t.report.splits.len();
    assert_eq!(
        (t.corridors().len(), multi, t.report.riders.len(), junctions),
        (551, 94, 4, 47),
        "riders {:#?}",
        t.report.riders
    );
    // The one covered corridor (rule 7) is the DLR's: east of Westferry its three tracks (to
    // Poplar, West India Quay and Canary Wharf) run together for 350 m, so after the first split
    // the third is wholly covered and joins the shared run.
    let covers: Vec<String> = t.report.covers.iter().map(|c| name(&c.at)).collect();
    assert_eq!(covers, ["Westferry"]);
    assert_eq!(DATA.layout.violations.len(), 8);
    // The DLR bundles with nothing: its corridors and junctions carry it alone.
    for c in t.ids().filter(|&c| t.lines(c).contains(&Line::Dlr)) {
        assert_eq!(t.lines(c), &set(&[Line::Dlr]), "{c:?}");
    }
    let dlr_junctions = t
        .report
        .splits
        .iter()
        .filter(|s| s.lines.contains(&Line::Dlr))
        .count();
    assert_eq!(dlr_junctions, 6);
}

#[test]
fn corridors_central() {
    let cases: [(&[Line], &str, &str); 8] = [
        (
            &[Line::Circle, Line::HammersmithCity, Line::Metropolitan],
            "Farringdon",
            "King's Cross St. Pancras",
        ),
        (
            &[Line::Circle, Line::HammersmithCity, Line::Metropolitan],
            "Moorgate",
            "Liverpool Street",
        ),
        (&[Line::Circle, Line::District], "Embankment", "Westminster"),
        (
            &[Line::Metropolitan, Line::Piccadilly],
            "Hillingdon",
            "Uxbridge",
        ),
        (
            &[Line::District, Line::HammersmithCity],
            "Barking",
            "East Ham",
        ),
        // M12: Overground lines on Tube track.
        (&[Line::Bakerloo, Line::Lioness], "Kenton", "South Kenton"),
        (
            &[Line::Bakerloo, Line::Lioness],
            "Queen's Park",
            "Kensal Green",
        ),
        (&[Line::District, Line::Mildmay], "Kew Gardens", "Richmond"),
    ];
    for (lines, a, b) in cases {
        for &line in lines {
            let route = route_lines(line, a, b);
            assert!(
                route.iter().all(|l| *l == set(lines)),
                "{line} {a} – {b}: {route:?}"
            );
        }
    }
}

#[test]
fn riders_exact() {
    let mut got: Vec<(Line, String, String, Line, usize)> = DATA
        .topology
        .report
        .riders
        .iter()
        .map(|r| {
            let (a, b) = (
                name(&Node::Station(r.a.clone())),
                name(&Node::Station(r.b.clone())),
            );
            let (a, b) = if a < b { (a, b) } else { (b, a) };
            (r.line, a, b, r.host, r.hops)
        })
        .collect();
    got.sort();
    let mut want: Vec<(Line, String, String, Line, usize)> = [
        (
            Line::Metropolitan,
            "Finchley Road",
            "Wembley Park",
            Line::Jubilee,
            6,
        ),
        (
            Line::Metropolitan,
            "Wembley Park",
            "Willesden Green",
            Line::Jubilee,
            3,
        ),
        (
            Line::Piccadilly,
            "Hammersmith (Dist&Picc Line)",
            "Turnham Green",
            Line::District,
            3,
        ),
        (
            Line::Piccadilly,
            "Acton Town",
            "Turnham Green",
            Line::District,
            2,
        ),
    ]
    .into_iter()
    .map(|(l, a, b, h, n)| (l, a.to_owned(), b.to_owned(), h, n))
    .collect();
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn rider_progress() {
    for r in &DATA.topology.report.riders {
        assert!(r.max_progress_err <= 0.01, "{r:?}");
        assert!((0.98..=1.02).contains(&r.length_ratio), "{r:?}");
    }
}

#[test]
fn tails_found() {
    let at: BTreeSet<String> = DATA
        .topology
        .report
        .splits
        .iter()
        .map(|s| name(&s.at))
        .collect();
    for station in [
        "Wembley Park",
        "Turnham Green",
        "Earl's Court",
        "Liverpool Street",
        "Aldgate East",
        "Tower Hill",
    ] {
        assert!(
            at.contains(station),
            "no junction next to {station}: {at:?}"
        );
    }
}

#[test]
fn aldgate_triangle() {
    let t = &DATA.topology;
    assert!(
        t.ids().all(|c| {
            let lines = t.lines(c);
            !(lines.contains(&Line::Metropolitan) && lines.contains(&Line::District))
        }),
        "a corridor carries both the Metropolitan and the District"
    );
    let route = route_lines(Line::HammersmithCity, "Liverpool Street", "Aldgate East");
    assert!(
        route.iter().any(|l| l.contains(&Line::District)),
        "{route:?}"
    );
}

#[test]
fn no_false_merges() {
    let t = &DATA.topology;
    for (x, y) in [
        (Line::Victoria, Line::Northern),
        (Line::Bakerloo, Line::Northern),
        (Line::Victoria, Line::Piccadilly),
        (Line::Central, Line::District),
        (Line::Central, Line::HammersmithCity),
        // M12: parallel but separate track.
        (Line::Elizabeth, Line::Central),
        (Line::Suffragette, Line::District),
        (Line::Liberty, Line::District),
        (Line::Weaver, Line::Elizabeth),
        (Line::Mildmay, Line::Windrush),
        // M12b: the DLR runs beside these on track of its own.
        (Line::Dlr, Line::District),
        (Line::Dlr, Line::Elizabeth),
        (Line::Dlr, Line::Jubilee),
        (Line::Dlr, Line::HammersmithCity),
        (Line::Dlr, Line::Mildmay),
        (Line::Dlr, Line::Windrush),
    ] {
        for c in t.ids() {
            let lines = t.lines(c);
            assert!(
                !(lines.contains(&x) && lines.contains(&y)),
                "{x} and {y} share corridor {c:?}"
            );
        }
    }
}

#[test]
fn routes_continuous() {
    let t = &DATA.topology;
    for (i, e) in DATA.network.edges().iter().enumerate() {
        let mut at = Node::Station(e.a.clone());
        assert!(!t.route(i).is_empty(), "edge {i} has no route");
        for piece in t.route(i) {
            let c = t.corridor(piece.corridor).expect("exists");
            assert_eq!(c.start(piece.forward), &at, "edge {i}");
            at = c.end(piece.forward).clone();
        }
        assert_eq!(at, Node::Station(e.b.clone()), "edge {i}");
    }
}

#[test]
fn no_folds() {
    for z in levels() {
        let zoom = f64::from(z);
        for (c, line, strand) in level(z).strands() {
            let source: Vec<Vec2> = strand
                .iter()
                .map(|v| Vec2::from(project(v.pos, zoom)))
                .collect();
            let drawn: Vec<Vec2> = strand.iter().map(|v| v.world_px(zoom)).collect();
            assert_eq!(reversed_segments(&source, &drawn), 0, "z{z} {c:?} {line}");
            assert_eq!(self_crossings(&drawn), 0, "z{z} {c:?} {line}");
        }
    }
}

/// Rule 12 on the drawn map: where a line has exactly two strands ending at a virtual junction,
/// they meet, so a slot change is drawn as one diagonal, not a sideways step.
#[test]
fn junction_joins_meet() {
    let (t, layout) = (&DATA.topology, &DATA.layout);
    for z in [12, 15] {
        let zoom = f64::from(z);
        let mut ends: HashMap<(u32, Line), Vec<Vec2>> = HashMap::new();
        for (c, line, strand) in level(z).strands() {
            let corridor = t.corridor(c).expect("exists");
            let forward = !layout.reversed(c);
            let (Some(first), Some(last)) = (strand.first(), strand.last()) else {
                continue;
            };
            for (node, end) in [
                (corridor.start(forward), first),
                (corridor.end(forward), last),
            ] {
                if let Node::Junction(j) = node {
                    ends.entry((*j, line)).or_default().push(end.world_px(zoom));
                }
            }
        }
        let joins: Vec<_> = ends.iter().filter(|(_, e)| e.len() == 2).collect();
        assert!(joins.len() > 20, "z{z}: only {} joins", joins.len());
        for ((j, line), e) in joins {
            let gap = (e[0] - e[1]).length();
            assert!(gap <= 0.5, "z{z} J{j} {line}: ends {gap:.2} px apart");
        }
    }
}

/// Rule 12 for trains: no path steps sideways where it passes a virtual junction.
#[test]
fn no_junction_steps() {
    let t = &DATA.topology;
    let junctions: HashSet<String> = t
        .corridors()
        .iter()
        .flat_map(|c| [(&c.u, c.rep.first()), (&c.v, c.rep.last())])
        .filter(|(node, _)| matches!(node, Node::Junction(_)))
        .filter_map(|(_, ll)| ll.map(|ll| format!("{ll:?}")))
        .collect();
    for z in levels() {
        let mut steps = Vec::new();
        for (i, e) in DATA.network.edges().iter().enumerate() {
            let path = level(z)
                .route_path(t, e.line, t.route(i))
                .expect("every edge has a path");
            for w in path.windows(2) {
                let sideways = (w[0].offset - w[1].offset).length() > 0.5;
                if w[0].pos == w[1].pos
                    && sideways
                    && junctions.contains(&format!("{:?}", w[0].pos))
                {
                    steps.push(format!(
                        "{} {} – {}",
                        e.line,
                        name(&Node::Station(e.a.clone())),
                        name(&Node::Station(e.b.clone()))
                    ));
                }
            }
        }
        assert_eq!(steps, Vec::<String>::new(), "z{z}");
    }
}

#[test]
fn no_side_flips() {
    let (t, layout) = (&DATA.topology, &DATA.layout);
    assert_eq!(layout.side_flips(t), Vec::new());
    for v in &layout.violations {
        let single = t.lines(v.into).len() == 1 || t.lines(v.out).len() == 1;
        assert!(
            single,
            "violation between multi-line corridors at {}",
            name(&v.at)
        );
    }
}

#[test]
fn capsules_cover() {
    for z in [12, 15] {
        let mut stations = 0;
        for station in DATA.network.stations() {
            let Some(capsule) = level(z).capsule(&DATA.topology, station) else {
                continue;
            };
            stations += 1;
            for &end in &capsule.ends {
                let d = segment_distance(end, capsule.from, capsule.to);
                assert!(d <= 2.0, "z{z} {}: end {d:.2} px off", station.name);
            }
        }
        assert_eq!(stations, DATA.network.stations().len(), "z{z}");
    }
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f64 {
    let dir = b - a;
    let length_sq = dir.dot(dir);
    let along = if length_sq == 0.0 {
        0.0
    } else {
        ((p - a).dot(dir) / length_sq).clamp(0.0, 1.0)
    };
    (p - (a + dir * along)).length()
}

/// A grid cell index.
type Cell = (i64, i64);

/// The prototype's overlap metric: the share of drawn line pixels (sampled every pixel, each
/// line's pixel counted once) lying within 2.5 px of another line's centre line, ignoring
/// pixels within 10 px of a station.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "pixel coordinates in London at z14 fit easily"
)]
fn overlap(z: u8, lines: impl Fn(Line) -> bool) -> f64 {
    const CELL: f64 = 8.0;
    const STATION_CELL: f64 = 16.0;
    let zoom = f64::from(z);
    let cell = |p: Vec2, size: f64| ((p.x / size).floor() as i64, (p.y / size).floor() as i64);
    let polys: Vec<(Line, Vec<Vec2>)> = DATA
        .network
        .edges()
        .iter()
        .enumerate()
        .filter(|(_, e)| lines(e.line))
        .filter_map(|(i, e)| {
            let path = level(z).route_path(&DATA.topology, e.line, DATA.topology.route(i))?;
            Some((e.line, path.iter().map(|v| v.world_px(zoom)).collect()))
        })
        .collect();
    let mut grid: HashMap<Cell, Vec<(Vec2, Vec2, Line)>> = HashMap::new();
    for (line, pts) in &polys {
        for w in pts.windows(2) {
            let (lo, hi) = (
                cell(Vec2::new(w[0].x.min(w[1].x), w[0].y.min(w[1].y)), CELL),
                cell(Vec2::new(w[0].x.max(w[1].x), w[0].y.max(w[1].y)), CELL),
            );
            for gx in lo.0..=hi.0 {
                for gy in lo.1..=hi.1 {
                    grid.entry((gx, gy)).or_default().push((w[0], w[1], *line));
                }
            }
        }
    }
    let mut stations: HashMap<Cell, Vec<Vec2>> = HashMap::new();
    for s in DATA.network.stations() {
        let p = Vec2::from(project(s.pos, zoom));
        stations.entry(cell(p, STATION_CELL)).or_default().push(p);
    }
    let near_station = |p: Vec2| {
        let (gx, gy) = cell(p, STATION_CELL);
        (gx - 1..=gx + 1).any(|x| {
            (gy - 1..=gy + 1).any(|y| {
                stations
                    .get(&(x, y))
                    .is_some_and(|v| v.iter().any(|&q| (p - q).length() < 10.0))
            })
        })
    };
    let (mut total, mut hit) = (0_usize, 0_usize);
    let mut seen: HashSet<(Line, i64, i64)> = HashSet::new();
    for (line, pts) in &polys {
        if pts.len() < 2 {
            continue;
        }
        for p in densify(pts, 1.0) {
            if !seen.insert((*line, p.x.round() as i64, p.y.round() as i64)) {
                continue;
            }
            total += 1;
            if near_station(p) {
                continue;
            }
            let (gx, gy) = cell(p, CELL);
            let best = (gx - 1..=gx + 1)
                .flat_map(|x| (gy - 1..=gy + 1).map(move |y| (x, y)))
                .filter_map(|key| grid.get(&key))
                .flatten()
                .filter(|(_, _, other)| other != line)
                .map(|&(a, b, _)| segment_distance(p, a, b))
                .fold(f64::INFINITY, f64::min);
            if best < 2.5 {
                hit += 1;
            }
        }
    }
    hit as f64 / total as f64
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "segments are a few hundred pixels long"
)]
fn densify(points: &[Vec2], step: f64) -> Vec<Vec2> {
    let mut out = vec![points[0]];
    for w in points.windows(2) {
        let d = w[1] - w[0];
        let n = ((d.length() / step).floor() as usize).max(1);
        out.extend((1..=n).map(|k| w[0] + d * (k as f64 / n as f64)));
    }
    out
}

#[test]
fn overlap_budget() {
    // The Tube lines alone, as the prototype measured. The design's budget was 3.5 % (2.90 %
    // measured) on the data before the M6 rebuild. On the M6 data the prototype itself measures
    // 3.62 %: the Metropolitan no longer rides the Jubilee from Willesden Green to Finchley Road
    // (curves only 87 % together), nor the Piccadilly the District from Earl's Court to Barons
    // Court (79–83 %). On the M12 data it is 3.57 %: TfL moved Bank's point and OSM's track by
    // Moorgate was edited.
    let share = overlap(14, |line| line.mode() == Mode::Tube);
    println!("Tube overlap at z14: {:.2} %", share * 100.0);
    assert!(
        share <= 0.0375,
        "Tube overlap at z14 is {:.2} %",
        share * 100.0
    );
}

#[test]
fn overlap_budget_without_the_dlr() {
    // M12a measured 5.64 % with the Elizabeth line and the Overground. The extra is separate
    // tracks running within 2.5 px of each other at z14 (about 15 m), mostly beside a shared
    // station: the Elizabeth line by the Central, the H&C and the Weaver, the Mildmay by the
    // Windrush (which share only junction track, so they don't bundle), the Suffragette and the
    // Liberty by the District. The Lioness and the Mildmay bundle with the Bakerloo and the
    // District where they share track, so they don't add to it. M12b keeps this budget for
    // every line but the DLR, so adding the DLR can't hide a change elsewhere.
    let share = overlap(14, |line| line != Line::Dlr);
    println!("overlap without the DLR at z14: {:.2} %", share * 100.0);
    assert!(share <= 0.0575, "overlap at z14 is {:.2} %", share * 100.0);
}

#[test]
fn overlap_budget_all_lines() {
    // M12b measured 6.27 % with the DLR. The DLR shares track with no other line, but runs on
    // its own track right beside the Elizabeth line from Pudding Mill Lane into Stratford and
    // beside the Jubilee from Stratford to Canning Town (the old North London line): DLR/Elizabeth
    // 0.54 % and DLR/Jubilee 0.27 % of all line pixels, DLR/Mildmay 0.06 % at Stratford.
    let share = overlap(14, |_| true);
    println!("overlap at z14: {:.2} %", share * 100.0);
    assert!(share <= 0.064, "overlap at z14 is {:.2} %", share * 100.0);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "timing only means something in a release build"
)]
fn build_time() {
    let network = load();
    let p = StrandParams::default();
    let start = Instant::now();
    let topology = Topology::build(&network, &p);
    let built = start.elapsed();
    let layout = Layout::new(&topology, &Line::ALL.into_iter().collect(), &p);
    let levels: Vec<StrandLevel> = levels()
        .map(|z| build_level(&topology, &layout, z, &p))
        .collect();
    let total = start.elapsed();
    println!(
        "topology {built:?}, with layout and {} levels {total:?}",
        levels.len()
    );
    assert!(total.as_millis() < 100, "took {total:?}");
}

/// Distance in pixels from `p` to the segment `a`–`b`.
fn screen_distance(p: ScreenPx, (a, b): (ScreenPx, ScreenPx)) -> f64 {
    let v = |q: ScreenPx| Vec2::new(q.x, q.y);
    segment_distance(v(p), v(a), v(b))
}

#[test]
fn geometry_paths_end_on_capsules() {
    // Every edge, both ways, through `Geometry` (rules 12–14) at a fractional zoom: the path
    // starts and ends on its stations' capsules, so a train at a station sits inside it.
    static GEOMETRY: LazyLock<Geometry> = LazyLock::new(|| Geometry::new(load()));
    let geometry = &*GEOMETRY;
    let (sw, ne) = geometry.network().bounds().expect("bounds");
    let mut viewport = Viewport::fit(sw, ne, 1200.0, 800.0);
    viewport.zoom = 14.4;
    for e in geometry.network().edges() {
        let forward = geometry.screen_path(e.line, &e.a, &e.b, &viewport);
        let mut backward = geometry.screen_path(e.line, &e.b, &e.a, &viewport);
        backward.reverse();
        assert!(forward.len() >= 2, "{:?} {} has no path", e.line, e.a);
        assert_eq!(forward, backward);
        for (station, end) in [(&e.a, forward[0]), (&e.b, forward[forward.len() - 1])] {
            let capsule = geometry.capsule(station, &viewport).expect("capsule");
            let d = screen_distance(end, capsule);
            assert!(d <= 2.0, "{:?} at {station}: {d:.2} px off", e.line);
        }
    }
    let strands = geometry.strands(&viewport).count();
    let expected: usize = DATA
        .topology
        .ids()
        .map(|c| DATA.layout.slots(c).count())
        .sum();
    assert_eq!(strands, expected, "each (corridor, line) once");
}
