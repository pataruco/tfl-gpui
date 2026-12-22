//! Synthetic tests for station names (M8 design section 4). Expected offsets come from the
//! Python prototype's `final/synthetic.py`.

use std::collections::{BTreeSet, HashMap};

use super::{
    DUP_M, LabelParams, LabelSize, LabelSizes, LevelInput, Placed, Placement, S_MAX, Sector, Slot,
    StationInput, StrandInput, hidden_twins, hidden_twins_among, hits_capsule, importance,
    order_key, overlap_interval, place_level,
};
use crate::strands::Vec2;
use crate::{Edge, LatLon, Line, Network, Station, StationId};

/// A 60 px label at 11 px: 60 × 17.75.
const SIZE: LabelSize = LabelSize {
    width: 60.0,
    height: 17.75,
};

/// Corner offset of rule 7: (R + GAP) / √2.
fn q() -> f64 {
    4.75 / 2f64.sqrt()
}

fn sid(id: &str) -> StationId {
    StationId::new(id)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "test stations have at most two lines"
)]
fn input_station(
    id: &str,
    name: &str,
    lines: &[Line],
    centre: Vec2,
    half: Vec2,
    axis: Vec2,
) -> StationInput {
    let n = lines.len() as u32;
    StationInput {
        id: sid(id),
        name: name.to_owned(),
        lines: lines.to_vec(),
        importance: 10 * n + if n >= 2 { 10 } else { 0 },
        centre,
        from: -half,
        to: half,
        axis,
        size: Some(SIZE),
        hidden_twin: false,
    }
}

/// Station a (an interchange: Central and Northern, with a 4 px vertical capsule) at
/// (1000, 1000) and station b (a dot) at (1000 + dx, 1000 + dy). The Central runs through both;
/// the Northern runs north–south through a.
fn pair(dx: f64, dy: f64, names: (&str, &str), b_lines: &[Line]) -> LevelInput {
    let a = Vec2::new(1000.0, 1000.0);
    let b = a + Vec2::new(dx, dy);
    let u = Vec2::new(dx, dy).unit_or_zero();
    let normal = Vec2::new(-u.y, u.x);
    let line = |line: Line, from: Vec2, to: Vec2| StrandInput {
        line,
        base: vec![from, to],
        offset: vec![Vec2::ZERO; 2],
    };
    LevelInput {
        level: 14,
        stations: vec![
            input_station(
                "a",
                names.0,
                &[Line::Central, Line::Northern],
                a,
                Vec2::new(0.0, 2.0),
                normal,
            ),
            input_station("b", names.1, b_lines, b, Vec2::ZERO, normal),
        ],
        strands: vec![
            line(Line::Central, a - u * 300.0, b + u * 300.0),
            line(
                Line::Northern,
                a + Vec2::new(-2.0, -300.0),
                a + Vec2::new(-2.0, 300.0),
            ),
        ],
        edges: vec![(0, 1)],
    }
}

fn simple_pair(dx: f64, dy: f64) -> LevelInput {
    pair(dx, dy, ("Bank", "Aldgate"), &[Line::Central])
}

fn only_east() -> LabelParams {
    LabelParams {
        sectors: vec![Sector::E],
        ..LabelParams::default()
    }
}

fn find<'a>(placed: &'a [Placed], id: &str) -> Option<&'a Placed> {
    placed.iter().find(|p| p.station.as_str() == id)
}

fn assert_label(placed: &[Placed], id: &str, slot: (Sector, u8), offset: [f64; 4]) {
    let label = find(placed, id).unwrap_or_else(|| panic!("{id} has no label: {placed:?}"));
    assert_eq!(
        label.slot,
        Slot {
            sector: slot.0,
            push_px: slot.1
        },
        "{id}"
    );
    for (got, want) in label.offset.iter().zip(offset) {
        assert!(
            (got - want).abs() < 1e-6,
            "{id}: {:?}, want {offset:?}",
            label.offset
        );
    }
}

const EAST: [f64; 4] = [4.75, -8.875, 64.75, 8.875];

#[test]
fn hidden_below_14() {
    let level = |id: &str| {
        vec![Placed {
            station: sid(id),
            offset: EAST,
            slot: Slot {
                sector: Sector::E,
                push_px: 0,
            },
        }]
    };
    let placement = Placement {
        levels: vec![level("14"), level("15"), level("16"), level("17")],
    };
    assert_eq!(placement.at(13.9).len(), 0);
    assert_eq!(placement.at(f64::NAN).len(), 0);
    assert_eq!(placement.at(14.0)[0].station.as_str(), "14");
    assert_eq!(placement.at(14.999)[0].station.as_str(), "14");
    assert_eq!(placement.at(15.0)[0].station.as_str(), "15");
    assert_eq!(placement.at(17.0)[0].station.as_str(), "17");
    assert_eq!(placement.at(25.0)[0].station.as_str(), "17");
}

#[test]
fn interchange_wins() {
    let placed = place_level(&simple_pair(0.0, 10.0), None, &only_east());
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert_label(&placed, "a", (Sector::E, 0), EAST);
}

#[test]
fn close_pair_both_fit() {
    let placed = place_level(&simple_pair(0.0, 10.0), None, &LabelParams::default());
    let q = q();
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert_label(
        &placed,
        "a",
        (Sector::NE, 0),
        [q, -2.0 - q - 17.75, q + 60.0, -2.0 - q],
    );
    assert_label(&placed, "b", (Sector::SE, 0), [q, q, q + 60.0, q + 17.75]);
}

#[test]
fn capsule_beats_priority() {
    // a's east box would cover b's capsule, so only b, the less important, is named.
    let placed = place_level(&simple_pair(10.0, 0.0), None, &only_east());
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert_label(&placed, "b", (Sector::E, 0), EAST);
}

#[test]
fn far_apart_both_show() {
    let placed = place_level(&simple_pair(0.0, 200.0), None, &LabelParams::default());
    assert_label(&placed, "a", (Sector::E, 0), EAST);
    assert_label(&placed, "b", (Sector::E, 0), EAST);
}

#[test]
fn far_apart_horizontal() {
    // The Northern runs north–south through a, so a's N box would sit on it: a goes NE.
    let placed = place_level(&simple_pair(200.0, 0.0), None, &LabelParams::default());
    let q = q();
    assert_label(
        &placed,
        "a",
        (Sector::NE, 0),
        [q, -2.0 - q - 17.75, q + 60.0, -2.0 - q],
    );
    assert_label(&placed, "b", (Sector::N, 0), [-30.0, -22.5, 30.0, -4.75]);
}

#[test]
fn stable_order() {
    // Equal importance: the name decides, whichever station has it.
    let both = [Line::Central, Line::Northern];
    for (names, winner) in [(("Bank", "Aldgate"), "b"), (("Aldgate", "Bank"), "a")] {
        let placed = place_level(&pair(0.0, 10.0, names, &both), None, &only_east());
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_label(&placed, winner, (Sector::E, 0), EAST);
    }
}

#[test]
fn overlap_grows_with_scale() {
    // The lower-bound counterexample: clear at s = 1, overlapping from s = 1.1875.
    let (c1, r1) = (Vec2::ZERO, [4.75, 4.75, 64.75, 22.5]);
    let (c2, r2) = (Vec2::new(40.0, 8.0), [-64.75, -22.5, -4.75, -4.75]);
    assert!(overlap_interval(c1, r1, c2, r2, 1.0).is_none());
    let (lo, hi) = overlap_interval(c1, r1, c2, r2, S_MAX).expect("overlap");
    assert!((lo - 1.1875).abs() < 1e-6, "{lo}");
    assert!((hi - S_MAX).abs() < 1e-12, "{hi}");
    // Symmetric.
    assert_eq!(
        overlap_interval(c2, r2, c1, r1, S_MAX),
        overlap_interval(c1, r1, c2, r2, S_MAX)
    );
}

#[test]
fn touching_is_not_overlap() {
    let c = Vec2::new(100.0, 100.0);
    assert!(
        overlap_interval(c, [0.0, 0.0, 10.0, 10.0], c, [10.0, 0.0, 20.0, 10.0], S_MAX).is_none()
    );
    assert!(
        overlap_interval(c, [0.0, 0.0, 10.0, 10.0], c, [9.0, 0.0, 20.0, 10.0], S_MAX).is_some()
    );
}

#[test]
fn capsule_clearance() {
    // A dot's stroke has radius 3.25; the default clearance is 0.5 px.
    let clear = LabelParams::default().cap_clear;
    assert!((clear - 0.5).abs() < 1e-12, "{clear}");
    let c = Vec2::new(500.0, 500.0);
    let rect = |gap: f64| [3.25 + gap, -5.0, 63.25 + gap, 5.0];
    let hit = |gap: f64| hits_capsule(c, rect(gap), c, Vec2::ZERO, Vec2::ZERO, clear, S_MAX);
    assert!(!hit(0.6), "0.6 px from the stroke is kept");
    assert!(hit(0.4), "0.4 px from the stroke is rejected");
    // A capsule 100 px east: clear at s = 1, but the station centres move apart as s grows, so
    // a box reaching towards it from the west collides only if it ends up over it.
    let other = Vec2::new(600.0, 500.0);
    let west_of_other = [100.0 - 3.25 - 10.0 - 60.0, -5.0, 100.0 - 3.25 - 10.0, 5.0];
    assert!(!hits_capsule(
        c,
        west_of_other,
        other,
        Vec2::ZERO,
        Vec2::ZERO,
        0.5,
        S_MAX
    ));
    let east_of_c = [3.25 + 1.0, -5.0, 3.25 + 1.0 + 200.0, 5.0];
    assert!(hits_capsule(
        c,
        east_of_c,
        other,
        Vec2::ZERO,
        Vec2::ZERO,
        0.5,
        S_MAX
    ));
}

#[test]
fn capsule_clearance_in_placement() {
    // a's only candidate is its east box at push 0, which ends at x = 64.75. A dot neighbour b
    // sits east of it, its stroke (radius 3.25) `gap` px from the box's end. Placement keeps
    // the default 0.5 px clearance: 0.4 px is rejected, 0.6 px is kept.
    let params = LabelParams {
        push_px: [0, 0, 0],
        ..only_east()
    };
    let at = |gap: f64| {
        let input = pair(
            64.75 + 3.25 + gap,
            0.0,
            ("Bank", "Aldgate"),
            &[Line::Central],
        );
        place_level(&input, None, &params)
    };
    let near = at(0.4);
    assert!(find(&near, "a").is_none(), "0.4 px: {near:?}");
    let clear = at(0.6);
    assert_label(&clear, "a", (Sector::E, 0), EAST);
}

fn network_station(id: &str, name: &str, pos: LatLon, lines: &[Line]) -> Station {
    Station {
        id: sid(id),
        name: name.to_owned(),
        pos,
        lines: lines.to_vec(),
        hub: None,
    }
}

fn edge(line: Line, a: &str, b: &str) -> Edge {
    Edge {
        line,
        a: sid(a),
        b: sid(b),
        path: Vec::new(),
    }
}

/// Two "Hammersmith" stations `metres` apart east–west near 51.49° N, on different lines.
fn hammersmiths(metres: f64) -> Network {
    let lat: f64 = 51.4925;
    let lon = -0.2246;
    // A degree of longitude at this latitude, in metres (Web Mercator sphere).
    let per_degree = 6_378_137.0 * lat.to_radians().cos() * std::f64::consts::PI / 180.0;
    let at = |east: f64| LatLon {
        lat,
        lon: lon + east / per_degree,
    };
    Network::new(
        vec![
            network_station(
                "HSC",
                "Hammersmith (H&C Line)",
                at(0.0),
                &[Line::Circle, Line::HammersmithCity],
            ),
            network_station(
                "HSD",
                "Hammersmith (Dist&Picc Line)",
                at(metres),
                &[Line::District, Line::Piccadilly],
            ),
            network_station(
                "X",
                "Goldhawk Road",
                at(-900.0),
                &[Line::Circle, Line::HammersmithCity],
            ),
            network_station(
                "Y",
                "Barons Court",
                at(metres + 900.0),
                &[Line::District, Line::Piccadilly],
            ),
        ],
        vec![
            edge(Line::Circle, "X", "HSC"),
            edge(Line::HammersmithCity, "X", "HSC"),
            edge(Line::District, "HSD", "Y"),
            edge(Line::Piccadilly, "HSD", "Y"),
        ],
    )
}

#[test]
fn same_name_merge() {
    // Equal importance (2 lines, terminus): "Hammersmith" ties, so the id decides: HSC first.
    let near = hammersmiths(300.0);
    let hidden = hidden_twins(&near, 500.0);
    assert_eq!(hidden, [sid("HSD")].into_iter().collect::<BTreeSet<_>>());
    let far = hammersmiths(800.0);
    assert!(hidden_twins(&far, 500.0).is_empty());
}

#[test]
fn same_name_merge_among_shown() {
    // With HSC left out (its lines hidden), HSD keeps the name.
    let near = hammersmiths(300.0);
    assert!(hidden_twins_among(&near, |id| *id != sid("HSC"), 500.0).is_empty());
    let both = hidden_twins_among(&near, |_| true, 500.0);
    assert_eq!(both, hidden_twins(&near, 500.0));
}

#[test]
fn importance_counts() {
    let net = hammersmiths(300.0);
    // 2 lines × 10, + 10 interchange, + 3 terminus.
    assert_eq!(importance(&net, &sid("HSC")), 33);
    assert_eq!(importance(&net, &sid("nowhere")), 0);
    let (hsc, hsd, z) = (sid("HSC"), sid("HSD"), sid("Z"));
    let a = order_key(33, "Hammersmith", &hsc);
    let b = order_key(33, "Hammersmith", &hsd);
    let c = order_key(40, "Zone", &z);
    assert!(c < a && a < b);
}

/// One interchange complex of three stations with different names, far beyond `DUP_M` of each
/// other, plus a lone station: the Tube's "Stratford" (Central, Jubilee), the main line's
/// "Stratford (London)" (Elizabeth) and "Stratford International" (Mildmay), all in `HUBSRA`.
fn stratford() -> Network {
    let at = |north: f64| LatLon {
        lat: 51.5416 + north / 111_320.0,
        lon: 0.0033,
    };
    let in_hub = |mut s: Station| {
        s.hub = Some("HUBSRA".to_owned());
        s
    };
    Network::new(
        vec![
            in_hub(network_station(
                "RAIL",
                "Stratford (London)",
                at(0.0),
                &[Line::Elizabeth],
            )),
            in_hub(network_station(
                "TUBE",
                "Stratford",
                at(800.0),
                &[Line::Central, Line::Jubilee],
            )),
            in_hub(network_station(
                "INTL",
                "Stratford International",
                at(1600.0),
                &[Line::Mildmay],
            )),
            network_station("LONE", "Maryland", at(-1500.0), &[Line::Elizabeth]),
        ],
        vec![
            edge(Line::Elizabeth, "LONE", "RAIL"),
            edge(Line::Central, "TUBE", "LONE"),
        ],
    )
}

#[test]
fn one_name_per_hub() {
    // The Tube station has most lines of its own, so it names the complex; the others are
    // hidden however far apart and whatever their names.
    let net = stratford();
    let hidden = hidden_twins(&net, DUP_M);
    assert_eq!(
        hidden,
        [sid("RAIL"), sid("INTL")]
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
    // With the Tube lines hidden the main line's station takes the name: on its own it is a
    // rail hub and a terminus (19), the international station neither (10).
    let shown = hidden_twins_among(&net, |id| *id != sid("TUBE"), DUP_M);
    assert_eq!(shown, [sid("INTL")].into_iter().collect::<BTreeSet<_>>());
    // A station alone in the complex keeps its name.
    let alone = hidden_twins_among(&net, |id| *id == sid("INTL"), DUP_M);
    assert!(alone.is_empty());
}

#[test]
fn hub_tie_goes_to_the_first_line() {
    // Canary Wharf: one line each, same name; the rail id sorts first, but the Jubilee comes
    // before the Elizabeth line in line order, so the Tube station names the complex.
    let pos = LatLon {
        lat: 51.5035,
        lon: -0.0191,
    };
    let in_hub = |mut s: Station| {
        s.hub = Some("HUBCAW".to_owned());
        s
    };
    let net = Network::new(
        vec![
            in_hub(network_station(
                "910GCANWHRF",
                "Canary Wharf",
                pos,
                &[Line::Elizabeth],
            )),
            in_hub(network_station(
                "940GZZLUCYF",
                "Canary Wharf",
                pos,
                &[Line::Jubilee],
            )),
        ],
        Vec::new(),
    );
    assert_eq!(
        hidden_twins(&net, DUP_M),
        [sid("910GCANWHRF")].into_iter().collect::<BTreeSet<_>>()
    );
}

#[test]
fn same_name_tie_goes_to_the_first_line() {
    // Bethnal Green: no hub, one line each, 463 m apart. The rail id sorts first, but the Central
    // comes before the Weaver in line order, so the Tube station keeps the name.
    let net = Network::new(
        vec![
            network_station(
                "910GBTHNLGR",
                "Bethnal Green",
                LatLon {
                    lat: 51.523_917,
                    lon: -0.059_568,
                },
                &[Line::Weaver],
            ),
            network_station(
                "940GZZLUBLG",
                "Bethnal Green",
                LatLon {
                    lat: 51.527_222,
                    lon: -0.055_506,
                },
                &[Line::Central],
            ),
        ],
        Vec::new(),
    );
    assert_eq!(
        hidden_twins(&net, DUP_M),
        [sid("910GBTHNLGR")].into_iter().collect::<BTreeSet<_>>()
    );
}

#[test]
fn importance_counts_the_whole_hub() {
    let net = stratford();
    // Four lines in the complex: 40, + 10 interchange, + 6 rail hub ("Stratford"), + 3 terminus
    // (the Central and the Elizabeth end at the toy stations).
    for id in ["RAIL", "TUBE", "INTL"] {
        assert_eq!(importance(&net, &sid(id)), 59, "{id}");
    }
    // No hub: only its own line, + 3 for the Elizabeth line ending there.
    assert_eq!(importance(&net, &sid("LONE")), 13);
}

#[test]
fn hidden_twin_gets_no_label() {
    let mut input = simple_pair(0.0, 200.0);
    input.stations[0].hidden_twin = true;
    let placed = place_level(&input, None, &LabelParams::default());
    assert!(find(&placed, "a").is_none());
    assert!(find(&placed, "b").is_some());
}

#[test]
fn monotone_levels() {
    // Level 15 named only a, so level 14 may not name b, though it has room.
    let input = simple_pair(0.0, 200.0);
    let above = vec![Placed {
        station: sid("a"),
        offset: EAST,
        slot: Slot {
            sector: Sector::E,
            push_px: 0,
        },
    }];
    let placed = place_level(&input, Some(&above), &LabelParams::default());
    assert!(find(&placed, "a").is_some());
    assert!(find(&placed, "b").is_none());
}

#[test]
fn sector_of_axis() {
    assert_eq!(Sector::of(Vec2::new(1.0, 0.0)), Sector::E);
    assert_eq!(Sector::of(Vec2::new(0.0, -1.0)), Sector::N);
    assert_eq!(Sector::of(Vec2::new(-1.0, 1.0)), Sector::SW);
    assert_eq!(Sector::of(Vec2::new(0.9, 0.3)), Sector::E);
    assert_eq!(Sector::of(Vec2::new(0.7, 0.75)), Sector::SE);
}

#[test]
fn sizes_from_map() {
    let sizes: HashMap<StationId, LabelSize> = [(sid("a"), SIZE)].into_iter().collect();
    assert_eq!(sizes.size(&sid("a")), Some(SIZE));
    assert_eq!(sizes.size(&sid("b")), None);
    let text = LabelSize::for_text(56.0, 11.0);
    assert!((text.width - 60.0).abs() < 1e-12 && (text.height - 17.75).abs() < 1e-12);
}

#[test]
fn close_pair_horizontal() {
    // b sits 10 px east on a horizontal line: a goes north-west, pushed 4 px, b north-east.
    let placed = place_level(&simple_pair(10.0, 0.0), None, &LabelParams::default());
    let (q, push) = (q(), 4.0 / 2f64.sqrt());
    assert_label(
        &placed,
        "a",
        (Sector::NW, 4),
        [
            -q - 60.0 - push,
            -2.0 - q - 17.75 - push,
            -q - push,
            -2.0 - q - push,
        ],
    );
    assert_label(&placed, "b", (Sector::NE, 0), [q, -q - 17.75, q + 60.0, -q]);
}

#[test]
fn s_max_is_two_to_the_0_999() {
    assert!((S_MAX - 2f64.powf(0.999)).abs() < 1e-15);
}
