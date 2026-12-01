//! Tests for moving trains smoothly between polls (milestone M5).
//!
//! Stations A, B, C are Green Park → Oxford Circus → Warren Street, adjacent on the Victoria line.

use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use tube_core::{Line, Location, Motion, Network, StationId, Stop, TrackPos, Train, match_trains};

const A: &str = "940GZZLUGPK";
const B: &str = "940GZZLUOXC";
const C: &str = "940GZZLUWRR";
const BRIXTON: &str = "940GZZLUBXN";

fn t0() -> Timestamp {
    "2026-12-01T12:00:00Z".parse().expect("valid timestamp")
}

fn at(seconds: f64) -> Timestamp {
    t0() + SignedDuration::from_secs_f64(seconds)
}

fn network() -> Network {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/network.json");
    Network::load(&path).expect("data/network.json should load")
}

fn train(ids: &[&str], stops: &[(&str, f64)]) -> Train {
    Train {
        line: Line::Victoria,
        vehicle_id: "201".to_owned(),
        destination: None,
        location: Location::Unknown,
        prediction_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        timeline: stops
            .iter()
            .map(|&(station, eta)| Stop {
                station: StationId::new(station),
                eta: at(eta),
            })
            .collect(),
    }
}

fn pos(from: &str, to: &str, progress: f64) -> TrackPos {
    TrackPos {
        line: Line::Victoria,
        from: StationId::new(from),
        to: StationId::new(to),
        progress,
    }
}

/// True if `p` is standing at `station` (the end of the stretch into it, or the start of the
/// stretch out of it).
fn is_at(p: &TrackPos, station: &str) -> bool {
    (p.to.as_str() == station && (p.progress - 1.0).abs() < 1e-9)
        || (p.from.as_str() == station && p.progress.abs() < 1e-9)
}

fn is_between(p: &TrackPos, from: &str, to: &str, progress: f64) -> bool {
    p.from.as_str() == from && p.to.as_str() == to && (p.progress - progress).abs() < 1e-6
}

/// A train at A at t0, due at B at t0+120 s and C at t0+240 s, no dwell.
fn abc_motion(network: &Network) -> Motion {
    let train = train(&["p1"], &[(B, 120.0), (C, 240.0)]);
    Motion::new(pos(A, B, 0.0), t0(), &train, network, 0.0)
}

#[test]
fn glides_halfway() {
    let p = abc_motion(&network()).position_at(at(60.0));
    assert!(is_between(&p, A, B, 0.5), "{p:?}");
}

#[test]
fn arrives_at_b() {
    let p = abc_motion(&network()).position_at(at(120.0));
    assert!(is_at(&p, B), "{p:?}");
}

#[test]
fn halfway_b_to_c() {
    let p = abc_motion(&network()).position_at(at(180.0));
    assert!(is_between(&p, B, C, 0.5), "{p:?}");
}

#[test]
fn stops_at_end() {
    let p = abc_motion(&network()).position_at(at(300.0));
    assert!(is_at(&p, C), "{p:?}");
}

#[test]
fn waits_at_break() {
    let network = network();
    let train = train(&["p1"], &[(B, 120.0), (BRIXTON, 240.0)]);
    let motion = Motion::new(pos(A, B, 0.0), t0(), &train, &network, 0.0);
    assert!(is_at(&motion.position_at(at(180.0)), B));
}

#[test]
fn dwells_at_stations() {
    let network = network();
    let train = train(&["p1"], &[(B, 120.0), (C, 240.0)]);
    let motion = Motion::new(pos(A, B, 0.0), t0(), &train, &network, 20.0);
    assert!(is_at(&motion.position_at(at(130.0)), B), "still dwelling");
    let p = motion.position_at(at(190.0));
    // Leaves B at 140 s, due at C at 240 s: at 190 s it is half way.
    assert!(is_between(&p, B, C, 0.5), "{p:?}");
}

#[test]
fn never_backwards() {
    let network = network();
    let far = train(&["p1"], &[(B, 600.0)]);
    let shown = Motion::new(pos(A, B, 0.6), t0(), &far, &network, 0.0);
    let newer = Motion::new(pos(A, B, 0.4), t0(), &far, &network, 0.0);
    let reconciled = shown.reconcile(newer, t0());
    for second in 0..=30 {
        let p = reconciled.position_at(at(f64::from(second)));
        assert!(
            p.progress >= 0.6 - 1e-9,
            "went back to {} at {second}s",
            p.progress
        );
    }
}

#[test]
fn eases_to_new_estimate() {
    let network = network();
    let far = train(&["p1"], &[(B, 6000.0)]);
    let shown = Motion::new(pos(A, B, 0.5), t0(), &far, &network, 0.0);
    let newer = Motion::new(pos(A, B, 0.7), t0(), &far, &network, 0.0);
    let reconciled = shown.reconcile(newer, t0());
    let halfway = reconciled.position_at(at(0.5)).progress;
    assert!(halfway > 0.5 && halfway < 0.7, "{halfway}");
    assert!(reconciled.position_at(at(1.0)).progress >= 0.7 - 1e-9);
}

#[test]
fn sleep_wake_waits_at_last_station() {
    let motion = abc_motion(&network());
    assert!(is_at(&motion.position_at(at(3600.0)), C));
    assert!(is_at(&motion.position_at(at(3630.0)), C));
}

#[test]
fn match_by_prediction_ids() {
    let old = [
        train(&["p1", "p2"], &[(B, 60.0)]),
        train(&["x9"], &[(C, 60.0)]),
    ];
    let new = [
        train(&["p7"], &[(A, 60.0)]),
        train(&["p2", "p3"], &[(B, 30.0)]),
    ];
    assert_eq!(match_trains(&old, &new), vec![(0, 1)]);
}
