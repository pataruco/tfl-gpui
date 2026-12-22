//! Station names (M8) on the committed `data/network.json` (design section 4, data tests).
//!
//! Label widths come from a pure fixture so the tests need no CoreText: the Helvetica AFM advance
//! sum × font / 1000 × 1.06, plus padding. Expected values come from the Python prototype re-run
//! with the same widths (`final/afm_fixture.py`); its every slot is in
//! `fixtures/labels_expected_afm_slots.json`.
//!
//! The prototype only knew the Tube, so the tests comparing with it ([`TUBE`]) show only the Tube
//! lines; the rest check every line ([`DATA`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use tube_core::strands::Vec2;
use tube_core::{
    DUP_M, Geometry, LabelParams, LabelSize, LevelInput, Line, MAX_LABEL_LEVEL, MIN_LABEL_LEVEL,
    Mode, Network, Placed, Placement, S_MAX, Sector, StationId, display_name, hidden_twins,
    hits_capsule, importance, order_key, overlap_interval,
};

/// Helvetica AFM advance widths in 1/1000 em, ASCII 32 to 126 (from the prototype's harness).
const AFM: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// Width of `text` in pixels at `font_px`, as the prototype's AFM fallback measures it.
fn afm_width(text: &str, font_px: f64) -> f64 {
    let units: u32 = text
        .chars()
        .map(|c| match c {
            '\u{2019}' => 222,
            ' '..='~' => u32::from(AFM[c as usize - 32]),
            _ => 556,
        })
        .sum();
    f64::from(units) * font_px / 1000.0 * 1.06
}

fn sizes(network: &Network, font_px: f64) -> HashMap<StationId, LabelSize> {
    network
        .stations()
        .iter()
        .map(|s| {
            let size = LabelSize::for_text(afm_width(&display_name(&s.name), font_px), font_px);
            (s.id.clone(), size)
        })
        .collect()
}

struct Data {
    geometry: Geometry,
    sizes: HashMap<StationId, LabelSize>,
    placement: Placement,
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    let geometry = Geometry::new(Network::load(&path).expect("data/network.json loads"));
    let sizes = sizes(geometry.network(), 11.0);
    let placement = Placement::compute(&geometry, &sizes, &LabelParams::default());
    Data {
        geometry,
        sizes,
        placement,
    }
});

/// Names placed with only the Tube lines shown, as in the prototype.
static TUBE: LazyLock<Placement> = LazyLock::new(|| {
    let tube: Vec<Line> = Line::ALL
        .into_iter()
        .filter(|l| l.mode() == Mode::Tube)
        .collect();
    placed_with(&tube).1
});

fn levels() -> impl Iterator<Item = u8> {
    MIN_LABEL_LEVEL..=MAX_LABEL_LEVEL
}

fn id_of(name: &str) -> StationId {
    DATA.geometry
        .network()
        .stations()
        .iter()
        .find(|s| display_name(&s.name) == name)
        .map_or_else(|| panic!("no station {name}"), |s| s.id.clone())
}

fn slot_name(label: &Placed) -> String {
    format!("{:?}+{}", label.slot.sector, label.slot.push_px)
}

fn find<'a>(placed: &'a [Placed], id: &StationId) -> Option<&'a Placed> {
    placed.iter().find(|l| &l.station == id)
}

/// Station centres at `level`, by id.
fn centres(input: &LevelInput) -> HashMap<&StationId, Vec2> {
    input.stations.iter().map(|s| (&s.id, s.centre)).collect()
}

#[test]
fn widths_match_the_prototype() {
    let w = |name: &str| afm_width(name, 11.0) + 4.0;
    assert!((w("Bank") - 30.573).abs() < 5e-4);
    assert!((w("King's Cross St. Pancras") - 132.948).abs() < 5e-4);
    assert!((w("Heathrow Terminal 4") - 112.205).abs() < 5e-4);
}

#[test]
fn shown_at_every_level() {
    let twins: HashSet<StationId> = ["940GZZLUERB", "940GZZLUHSD", "940GZZLUPAH"]
        .into_iter()
        .map(StationId::new)
        .collect();
    for z in levels() {
        let placed = TUBE.level(z);
        assert_eq!(placed.len(), 269, "z{z}");
        let named: HashSet<&StationId> = placed.iter().map(|l| &l.station).collect();
        let unnamed: HashSet<StationId> = DATA
            .geometry
            .network()
            .stations()
            .iter()
            .filter(|s| s.lines.iter().any(|l| l.mode() == Mode::Tube))
            .filter(|s| !named.contains(&s.id))
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(unnamed, twins, "z{z}");
    }
    assert!(find(TUBE.level(14), &id_of("Warren Street")).is_some());
}

#[test]
fn shown_at_every_level_on_every_line() {
    // M12b: 456 stations. Each interchange complex gets one name (rule 5): the 30 complexes
    // with two or more stations leave 36 unnamed (Paddington 3; Liverpool Street, Whitechapel,
    // Canary Wharf and Stratford 2 each; 25 others 1). Same-name pairs outside a complex leave 2
    // more: the Bakerloo's Edgware Road and the Weaver's Bethnal Green (the Central's wins the
    // tie on line order, as in a complex). 418 are named at every level. (M12a: 411 stations,
    // 25 complexes, 31 unnamed, 380 named.)
    let network = DATA.geometry.network();
    let hidden = hidden_twins(network, DUP_M);
    assert_eq!(hidden.len(), 38, "{hidden:?}");
    for z in levels() {
        let placed = DATA.placement.level(z);
        assert_eq!(placed.len(), 418, "z{z}");
        let named: HashSet<&StationId> = placed.iter().map(|l| &l.station).collect();
        let unnamed: BTreeSet<StationId> = network
            .stations()
            .iter()
            .filter(|s| !named.contains(&s.id))
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(unnamed, hidden, "z{z}");
        for (hub, stations) in network.hubs() {
            let with_name = stations.iter().filter(|s| named.contains(&s.id)).count();
            assert_eq!(with_name, 1, "{hub} z{z}");
        }
        assert!(named.contains(&StationId::new("940GZZLUBLG")), "z{z}");
        assert!(!named.contains(&StationId::new("910GBTHNLGR")), "z{z}");
        // Who names a complex: the most important station on its own, the first line in line
        // order (Tube, DLR, Elizabeth line, Overground) on a tie. The DLR's Canary Wharf,
        // Canning Town and Shadwell are junctions, so they name theirs; at Custom House the DLR
        // wins the tie with the Elizabeth line.
        for id in [
            "940GZZLULVT",
            "940GZZLUPAC",
            "940GZZLUEUS",
            "910GSTFD",
            "940GZZLUSBC",
            "940GZZDLCAN",
            "910GHGHI",
            "940GZZLUBNK",
            "940GZZLUWHM",
            "940GZZDLCGT",
            "940GZZDLSHA",
            "940GZZDLCUS",
        ] {
            assert!(named.contains(&StationId::new(id)), "{id} z{z}");
        }
    }
}

/// Exact overlap test for every pair, plus an independent check at 401 sampled scales.
fn assert_no_overlaps(
    placement: &Placement,
    geometry: &Geometry,
    sizes: &HashMap<StationId, LabelSize>,
) {
    for z in levels() {
        let input = geometry.label_level(z, sizes);
        let centre = centres(&input);
        let placed = placement.level(z);
        let mut exact = 0;
        let mut sampled = 0;
        for (i, a) in placed.iter().enumerate() {
            for b in &placed[i + 1..] {
                let (ca, cb) = (centre[&a.station], centre[&b.station]);
                if overlap_interval(ca, a.offset, cb, b.offset, S_MAX).is_some() {
                    exact += 1;
                }
                for k in 0..=400 {
                    let s = 1.0 + (S_MAX - 1.0) * f64::from(k) / 400.0;
                    let ra = [
                        ca.x * s + a.offset[0],
                        ca.y * s + a.offset[1],
                        ca.x * s + a.offset[2],
                        ca.y * s + a.offset[3],
                    ];
                    let rb = [
                        cb.x * s + b.offset[0],
                        cb.y * s + b.offset[1],
                        cb.x * s + b.offset[2],
                        cb.y * s + b.offset[3],
                    ];
                    if ra[0] < rb[2] - 1e-4
                        && rb[0] < ra[2] - 1e-4
                        && ra[1] < rb[3] - 1e-4
                        && rb[1] < ra[3] - 1e-4
                    {
                        sampled += 1;
                        break;
                    }
                }
            }
        }
        assert_eq!((exact, sampled), (0, 0), "z{z}: overlapping pairs");
    }
}

/// Rule 8's test with no clearance: no label over another station's capsule anywhere.
fn assert_no_label_over_capsule(
    placement: &Placement,
    geometry: &Geometry,
    sizes: &HashMap<StationId, LabelSize>,
) {
    for z in levels() {
        let input = geometry.label_level(z, sizes);
        let centre = centres(&input);
        let mut hits = Vec::new();
        for label in placement.level(z) {
            let c = centre[&label.station];
            for other in &input.stations {
                if other.id != label.station
                    && hits_capsule(
                        c,
                        label.offset,
                        other.centre,
                        other.from,
                        other.to,
                        0.0,
                        S_MAX,
                    )
                {
                    hits.push((label.station.clone(), other.id.clone()));
                }
            }
        }
        assert!(hits.is_empty(), "z{z}: {hits:?}");
    }
}

#[test]
fn no_overlaps() {
    assert_no_overlaps(&DATA.placement, &DATA.geometry, &DATA.sizes);
}

#[test]
fn no_label_over_another_capsule() {
    assert_no_label_over_capsule(&DATA.placement, &DATA.geometry, &DATA.sizes);
}

#[test]
fn monotone() {
    for z in MIN_LABEL_LEVEL..MAX_LABEL_LEVEL {
        let above: HashSet<&StationId> = DATA
            .placement
            .level(z + 1)
            .iter()
            .map(|l| &l.station)
            .collect();
        for label in DATA.placement.level(z) {
            assert!(above.contains(&label.station), "z{z}: {:?}", label.station);
        }
    }
}

#[test]
fn deterministic() {
    let again = Placement::compute(&DATA.geometry, &DATA.sizes, &LabelParams::default());
    assert_eq!(again, DATA.placement);
}

#[test]
fn importance_and_order() {
    let network = DATA.geometry.network();
    let imp = |name: &str| importance(network, &id_of(name));
    assert_eq!(imp("King's Cross St. Pancras"), 76);
    assert_eq!(imp("Baker Street"), 60);
    assert_eq!(imp("Waterloo"), 59);
    // M12b: Bank's complex adds the DLR (43 → 53).
    assert_eq!(imp("Bank"), 53);
    // M12: importance counts the whole complex. Liverpool Street adds the Elizabeth line and
    // the Weaver (56 → 79), Paddington the Elizabeth line (69), Stratford the Elizabeth line,
    // the Mildmay and (M12b) the DLR (63 → 73); every station of a complex scores the same.
    assert_eq!(imp("Liverpool Street"), 79);
    assert_eq!(imp("Paddington"), 69);
    assert_eq!(imp("Stratford"), 73);
    for id in ["940GZZLULVT", "910GLIVSTLL", "910GLIVST"] {
        assert_eq!(importance(network, &StationId::new(id)), 79, "{id}");
    }
    let mut keyed: Vec<(u32, String, StationId)> = network
        .stations()
        .iter()
        .map(|s| {
            (
                importance(network, &s.id),
                display_name(&s.name),
                s.id.clone(),
            )
        })
        .collect();
    keyed.sort_by(|a, b| order_key(a.0, &a.1, &a.2).cmp(&order_key(b.0, &b.1, &b.2)));
    // A complex's stations share their importance and name, so they come together: the first
    // four places. With the DLR, Stratford (73) passes Paddington (69).
    let mut places: Vec<&str> = keyed.iter().map(|k| k.1.as_str()).collect();
    places.dedup();
    assert_eq!(
        &places[..4],
        [
            "Liverpool Street",
            "King's Cross St. Pancras",
            "Stratford",
            "Paddington"
        ]
    );
}

#[test]
fn slots() {
    let all = |s: &'static str| [s; 4];
    let cases: [(&str, [&str; 4]); 10] = [
        ("Bank", all("E+4")),
        ("Canary Wharf", all("NE+0")),
        ("King's Cross St. Pancras", all("NW+0")),
        ("Waterloo", all("W+4")),
        ("Embankment", all("E+4")),
        ("Morden", all("W+0")),
        ("Warren Street", all("NW+2")),
        ("Great Portland Street", ["SE+0", "N+4", "S+0", "S+0"]),
        ("Liverpool Street", ["NE+0", "SW+4", "SW+4", "SW+4"]),
        ("Baker Street", ["NW+0", "NW+0", "SE+0", "SE+0"]),
    ];
    let mut wrong = Vec::new();
    for (name, want) in cases {
        let id = id_of(name);
        for (z, want) in levels().zip(want) {
            let got = find(TUBE.level(z), &id).map_or_else(|| "none".to_owned(), slot_name);
            if got != want {
                wrong.push(format!("{name} z{z}: {got}, want {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// One prototype slot: sector name, push and offset.
type GoldenSlot = (String, u8, [f64; 4]);

/// The prototype's slots: level → station → slot.
fn golden() -> BTreeMap<u8, BTreeMap<String, GoldenSlot>> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/labels_expected_afm_slots.json");
    let text = std::fs::read_to_string(path).expect("golden file");
    let json: serde_json::Value = serde_json::from_str(&text).expect("golden JSON");
    let mut out = BTreeMap::new();
    for (level, stations) in json.as_object().expect("object") {
        let mut by_station = BTreeMap::new();
        for (id, slot) in stations.as_object().expect("object") {
            let sector = slot["sector"].as_str().expect("sector").to_owned();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "push is 0, 2 or 4"
            )]
            let push = slot["push"].as_f64().expect("push") as u8;
            let r: Vec<f64> = slot["rect_offset"]
                .as_array()
                .expect("rect")
                .iter()
                .map(|v| v.as_f64().expect("number"))
                .collect();
            by_station.insert(id.clone(), (sector, push, [r[0], r[1], r[2], r[3]]));
        }
        out.insert(level.parse().expect("level"), by_station);
    }
    out
}

#[test]
fn golden_file() {
    let golden = golden();
    let mut total = 0;
    let mut same = 0;
    let mut differ = Vec::new();
    for z in levels() {
        let want = &golden[&z];
        let placed = TUBE.level(z);
        let got: BTreeMap<&str, &Placed> = placed.iter().map(|l| (l.station.as_str(), l)).collect();
        for (id, (sector, push, offset)) in want {
            total += 1;
            match got.get(id.as_str()) {
                Some(l)
                    if format!("{:?}", l.slot.sector) == *sector
                        && l.slot.push_px == *push
                        && l.offset
                            .iter()
                            .zip(offset)
                            .all(|(a, b)| (a - b).abs() < 2e-3) =>
                {
                    same += 1;
                }
                other => differ.push(format!(
                    "z{z} {id}: {:?}, want {sector}+{push} {offset:?}",
                    other.map(|l| (slot_name(l), l.offset))
                )),
            }
        }
        assert_eq!(got.len(), want.len(), "z{z}");
    }
    println!("golden: {same}/{total} slots match");
    for d in &differ {
        println!("  {d}");
    }
    assert!(
        same * 100 >= total * 95,
        "{same}/{total} match: {differ:#?}"
    );
}

/// The compass sector of a label's centre seen from its station (the harness's `side_of`).
fn side_of(label: &Placed) -> Sector {
    let o = label.offset;
    Sector::of(Vec2::new(
        f64::midpoint(o[0], o[2]),
        f64::midpoint(o[1], o[3]),
    ))
}

#[test]
fn boundary_behaviour() {
    let mut side_changes = Vec::new();
    let mut moved = Vec::new();
    for z in MIN_LABEL_LEVEL..MAX_LABEL_LEVEL {
        let (lower, upper) = (TUBE.level(z), TUBE.level(z + 1));
        let mut sides = 0;
        let mut jumps = 0;
        for a in lower {
            let Some(b) = find(upper, &a.station) else {
                continue;
            };
            sides += usize::from(side_of(a) != side_of(b));
            let jump = a
                .offset
                .iter()
                .zip(b.offset)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0, f64::max);
            jumps += usize::from(jump > 1.0);
        }
        side_changes.push(sides);
        moved.push(jumps);
    }
    println!("side changes {side_changes:?}, moved > 1 px {moved:?}");
    for (got, limit) in side_changes.iter().zip([20, 13, 3]) {
        assert!(*got <= limit + 3, "side changes {side_changes:?}");
    }
    for (got, limit) in moved.iter().zip([26, 23, 5]) {
        assert!(*got <= limit + 3, "moved {moved:?}");
    }
}

#[test]
fn sides_at_z14() {
    let mut count: BTreeMap<Sector, i32> = BTreeMap::new();
    for label in TUBE.level(14) {
        *count.entry(label.slot.sector).or_default() += 1;
    }
    let want = [
        (Sector::E, 33),
        (Sector::NE, 73),
        (Sector::N, 32),
        (Sector::NW, 76),
        (Sector::W, 8),
        (Sector::SW, 13),
        (Sector::S, 13),
        (Sector::SE, 21),
    ];
    println!("sides at z14: {count:?}");
    for (sector, n) in want {
        let got = count.get(&sector).copied().unwrap_or(0);
        assert!((got - n).abs() <= 3, "{sector:?}: {got}, want {n} ± 3");
    }
}

#[test]
fn large_font() {
    // At 18 px the pruning reach (rule 15) must still find every pair.
    let sizes = sizes(DATA.geometry.network(), 18.0);
    let placement = Placement::compute(&DATA.geometry, &sizes, &LabelParams::default());
    assert_no_overlaps(&placement, &DATA.geometry, &sizes);
    assert_no_label_over_capsule(&placement, &DATA.geometry, &sizes);
    println!(
        "18 px: shown {:?}",
        levels()
            .map(|z| placement.level(z).len())
            .collect::<Vec<_>>()
    );
}

#[test]
fn compute_time() {
    let data = &*DATA;
    let start = Instant::now();
    let placement = Placement::compute(&data.geometry, &data.sizes, &LabelParams::default());
    let elapsed = start.elapsed();
    println!("Placement::compute, all 4 levels: {elapsed:?}");
    assert_eq!(placement, data.placement);
}

// --- Hidden lines (M10) ---

/// Places names with only `lines` shown.
fn placed_with(lines: &[Line]) -> (Geometry, Placement) {
    let mut geometry = DATA.geometry.clone();
    geometry.set_visible(&lines.iter().copied().collect());
    let placement = Placement::compute(&geometry, &DATA.sizes, &LabelParams::default());
    (geometry, placement)
}

/// With only `lines` shown, `id` is named at every level and its twins are not.
fn assert_twin_named(lines: &[Line], id: &str, name: &str) {
    let (geometry, placement) = placed_with(lines);
    let id = StationId::new(id);
    for z in levels() {
        let placed = placement.level(z);
        assert!(
            find(placed, &id).is_some(),
            "{lines:?} z{z}: {name} not on {id:?}"
        );
        let same: Vec<&StationId> = placed
            .iter()
            .filter(|l| {
                geometry
                    .network()
                    .station(&l.station)
                    .is_some_and(|s| display_name(&s.name) == name)
            })
            .map(|l| &l.station)
            .collect();
        assert_eq!(same, vec![&id], "{lines:?} z{z}: one {name}");
    }
}

#[test]
fn twin_named_when_kept_twin_hidden() {
    assert_twin_named(&[Line::Bakerloo], "940GZZLUERB", "Edgware Road");
    assert_twin_named(&[Line::HammersmithCity], "940GZZLUPAH", "Paddington");
    assert_twin_named(
        &[Line::District, Line::Piccadilly],
        "940GZZLUHSD",
        "Hammersmith",
    );
}

#[test]
fn every_line_hidden() {
    let (geometry, placement) = placed_with(&[]);
    assert!(geometry.visible().is_empty());
    for z in levels() {
        assert_eq!(placement.level(z), [], "z{z}");
        assert_eq!(
            geometry.label_level(z, &DATA.sizes).stations.len(),
            0,
            "z{z}"
        );
    }
}

#[test]
fn hidden_line_edges_left_out() {
    let (geometry, _) = placed_with(&[Line::Victoria]);
    let input = geometry.label_level(14, &DATA.sizes);
    let victoria = geometry
        .network()
        .edges()
        .iter()
        .filter(|e| e.line == Line::Victoria)
        .count();
    assert_eq!(input.edges.len(), victoria);
}
