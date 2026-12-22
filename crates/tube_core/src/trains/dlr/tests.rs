//! Checks of the way DLR trains are taken to run towards each destination, on the committed
//! `data/network.json` (read from disk; nothing is fetched).

use std::path::Path;
use std::sync::LazyLock;

use super::{Route, stretches, through};
use crate::{Line, Network, StationId};

static NETWORK: LazyLock<Network> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json loads")
});

fn dlr_stations() -> Vec<StationId> {
    NETWORK
        .stations()
        .iter()
        .filter(|s| s.lines.contains(&Line::Dlr))
        .map(|s| s.id.clone())
        .collect()
}

fn id(code: &str) -> StationId {
    StationId::new(format!("940GZZDL{code}"))
}

#[test]
fn no_station_has_two_shortest_ways_to_any_destination() {
    // Before `DLR_NO_THROUGH`, 61 (destination, station) pairs had two: Poplar towards
    // Lewisham by West India Quay or by Westferry, Stratford High Street towards Lewisham by
    // Stratford or round by Canning Town, and so on.
    for terminus in dlr_stations() {
        let stretches = stretches(&terminus, &NETWORK);
        for x in dlr_stations() {
            let ways: Vec<usize> = stretches
                .iter()
                .filter(|((from, _), _)| *from == x)
                .map(|(_, &d)| d)
                .collect();
            let Some(&shortest) = ways.iter().min() else {
                continue;
            };
            assert_eq!(
                ways.iter().filter(|&&d| d == shortest).count(),
                1,
                "{x} has two shortest ways to {terminus}"
            );
        }
    }
}

#[test]
fn every_way_runs_on_to_its_destination() {
    for terminus in dlr_stations() {
        let route = Route::to(&terminus, &NETWORK);
        for (x, y) in &route.next {
            assert_eq!(
                route.hops[x],
                route.hops[y] + 1,
                "{x} → {y} towards {terminus}"
            );
            if let Some(z) = route.next.get(y) {
                assert!(through(x, y, z), "{x} → {y} → {z} towards {terminus}");
            }
        }
    }
}

#[test]
fn lewisham_trains_from_poplar_call_at_west_india_quay() {
    let route = Route::to(&id("LEW"), &NETWORK);
    assert_eq!(route.next[&id("POP")], id("WIQ"));
    assert_eq!(route.next[&id("WFE")], id("CAN"));
    assert_eq!(route.next[&id("WIQ")], id("CAN"));
    // Canary Wharf is where the Bank and Stratford branches meet; Westferry has only Limehouse
    // before it.
    assert_eq!(route.before(&id("CAN")), [&id("WFE"), &id("WIQ")]);
    assert_eq!(route.before(&id("WFE")), [&id("LIM")]);
}

#[test]
fn woolwich_trains_meet_at_canning_town() {
    let route = Route::to(&id("WLA"), &NETWORK);
    assert_eq!(route.before(&id("CGT")), [&id("EIN"), &id("STL")]);
    // No Woolwich Arsenal train comes from the Beckton branch.
    assert!(!route.hops.contains_key(&id("RVC")));
}

#[test]
fn bank_trains_meet_at_westferry() {
    let route = Route::to(&id("BNK"), &NETWORK);
    assert_eq!(route.before(&id("WFE")), [&id("POP"), &id("WIQ")]);
    assert_eq!(route.next[&id("CAN")], id("WIQ"));
}
