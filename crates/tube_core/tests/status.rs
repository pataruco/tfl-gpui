//! Tests for line status (milestone M10): parsing TfL's `/Line/Mode/tube/Status`, ranking
//! severities and picking each line's worst status.

use std::collections::BTreeMap;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use tube_core::{
    Line, LineState, LineStatusEntry, Mode, STATUS_STALE_AFTER, StatusItem, StatusState,
    UNKNOWN_STATUS, badness, parse_line_status, status_path, worst,
};

fn fixture(name: &str) -> Vec<LineStatusEntry> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let json = std::fs::read_to_string(&path).expect("fixture reads");
    parse_line_status(&json).expect("fixture parses")
}

fn item(severity: i32, description: &str, reason: Option<&str>) -> StatusItem {
    StatusItem {
        status_severity: severity,
        status_severity_description: description.to_owned(),
        reason: reason.map(str::to_owned),
    }
}

fn entry(id: &str, items: Vec<StatusItem>) -> LineStatusEntry {
    LineStatusEntry {
        id: id.to_owned(),
        line_statuses: items,
    }
}

#[test]
fn badness_ranks_by_how_bad() {
    // Closed > Suspended > Planned Closure > Part Suspended > Part Closure > Severe > Bus
    // > Reduced > Minor > Special > Information > Good.
    let order = [1, 2, 4, 3, 5, 6, 8, 7, 9, 0, 19, 10];
    for pair in order.windows(2) {
        assert!(
            badness(pair[0]) > badness(pair[1]),
            "{} should be worse than {}",
            pair[0],
            pair[1]
        );
    }
    assert_eq!(badness(1), badness(20));
    assert_eq!(badness(1), badness(16));
    assert_eq!(badness(5), badness(11));
    assert_eq!(badness(8), badness(15));
    assert_eq!(badness(9), badness(17));
    assert_eq!(badness(0), badness(12));
    assert_eq!(badness(0), badness(14));
    assert_eq!(badness(13), badness(19));
    assert_eq!(badness(10), 0);
    assert_eq!(badness(18), 0);
}

#[test]
fn unknown_code_ranks_as_something_reported() {
    assert_eq!(badness(99), 25);
    assert_eq!(badness(-1), 25);
    assert!(badness(99) < badness(9));
    assert!(badness(99) > badness(0));
}

#[test]
fn worst_is_highest_badness() {
    let entries = [entry(
        "victoria",
        vec![
            item(10, "Good Service", None),
            item(9, "Minor Delays", Some("Signal failure.")),
        ],
    )];
    let state = &worst(&entries)[&Line::Victoria];
    assert_eq!(state.severity, 9);
    assert_eq!(state.description, "Minor Delays");
    assert_eq!(state.reasons, vec!["Signal failure.".to_owned()]);
}

#[test]
fn service_closed_is_worse_than_good_service() {
    // A plain minimum of the codes would pick 10 here.
    let entries = [entry(
        "district",
        vec![
            item(20, "Service Closed", None),
            item(10, "Good Service", None),
        ],
    )];
    assert_eq!(worst(&entries)[&Line::District].severity, 20);
}

#[test]
fn ties_keep_the_first() {
    let entries = [entry(
        "central",
        vec![item(1, "Closed", None), item(20, "Service Closed", None)],
    )];
    assert_eq!(worst(&entries)[&Line::Central].description, "Closed");
}

#[test]
fn several_entries_keep_every_reason() {
    let map = worst(&fixture("status_edge.json"));
    let bakerloo = &map[&Line::Bakerloo];
    assert_eq!(bakerloo.severity, 5);
    assert_eq!(bakerloo.description, "Part Closure");
    // Trimmed, blanks dropped, duplicates dropped, in order.
    assert_eq!(
        bakerloo.reasons,
        vec![
            "Bakerloo Line: Minor delays due to an earlier signal failure.".to_owned(),
            "No service between Queen's Park and Harrow & Wealdstone.".to_owned(),
        ]
    );
}

#[test]
fn edge_fixture_codes() {
    let map = worst(&fixture("status_edge.json"));
    let severity = |line: Line| map.get(&line).map(|s| s.severity);
    assert_eq!(severity(Line::Central), Some(0));
    assert!(map[&Line::Central].reasons.is_empty(), "blank reason");
    assert_eq!(severity(Line::Circle), Some(16));
    assert_eq!(severity(Line::District), Some(20));
    assert!(map[&Line::District].reasons.is_empty(), "null reason");
    assert_eq!(severity(Line::Jubilee), Some(99), "unknown beats good");
    assert_eq!(severity(Line::Victoria), Some(10));
}

#[test]
fn not_now_entry_still_counts() {
    // TfL marks W&C's Saturday closure `isNow: false` while it is in force.
    let map = worst(&fixture("status_edge.json"));
    assert_eq!(map[&Line::WaterlooCity].description, "Planned Closure");
}

#[test]
fn unknown_id_ignored_and_missing_lines_absent() {
    // "tram" is no line on the map. "dlr" was unknown too until M12b put the DLR on the map.
    let map = worst(&fixture("status_edge.json"));
    let lines: Vec<Line> = map.keys().copied().collect();
    assert_eq!(
        lines,
        vec![
            Line::Bakerloo,
            Line::Central,
            Line::Circle,
            Line::District,
            Line::Jubilee,
            Line::Victoria,
            Line::WaterlooCity,
            Line::Dlr,
        ]
    );
    assert_eq!(map[&Line::Dlr].description, "Closed");
}

#[test]
fn missing_is_unknown() {
    let map: BTreeMap<Line, LineState> = worst(&fixture("status_edge.json"));
    assert_eq!(UNKNOWN_STATUS, "Unknown");
    let state = StatusState::default();
    assert_eq!(state.describe(Line::Northern), "Unknown");
    let mut state = StatusState::default();
    state.apply(Ok(fixture("status_edge.json")), Timestamp::UNIX_EPOCH);
    assert_eq!(state.describe(Line::Northern), "Unknown");
    assert_eq!(state.describe(Line::Bakerloo), "Part Closure");
    assert_eq!(state.lines(), &map);
}

#[test]
fn live_tube_fixture_covers_the_tube_lines() {
    let map = worst(&fixture("status.json"));
    assert_eq!(map.len(), 11);
    assert!(map.keys().all(|line| line.mode() == Mode::Tube));
}

#[test]
fn live_fixture_covers_all_lines() {
    // `/Line/Mode/tube,dlr,elizabeth-line,overground/Status` (2026-12-22), what `status_path()`
    // asks for since M12b: 19 entries, one per line on the map, no more.
    let entries = fixture("status_modes.json");
    assert_eq!(entries.len(), 19);
    let mut ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    ids.sort_unstable();
    let mut want: Vec<&str> = Line::ALL.iter().map(|line| line.id()).collect();
    want.sort_unstable();
    assert_eq!(ids, want);
    let map = worst(&entries);
    assert_eq!(map.len(), Line::ALL.len());
    assert_eq!(map[&Line::Dlr].description, "Good Service");
    assert_eq!(map[&Line::Victoria].description, "Minor Delays");
    for line in Line::ALL {
        let state = &map[&line];
        assert!(!state.description.is_empty(), "{line:?}");
        // Good Service entries arrive with no reason at all.
        if state.severity == 10 {
            assert!(state.reasons.is_empty(), "{line:?}");
        }
    }
}

#[test]
fn status_request_asks_for_every_mode_on_the_map() {
    assert_eq!(
        status_path(),
        "/Line/Mode/tube,dlr,elizabeth-line,overground/Status"
    );
}

#[test]
fn live_status_of_every_line_but_the_dlr() {
    // What `status_path()` returned in M12a (2026-12-22), before the DLR's mode was asked for:
    // one entry per line on the map but the DLR, whose status stays unknown.
    let entries = fixture("status_lines.json");
    assert_eq!(entries.len(), 18);
    let mut ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    ids.sort_unstable();
    let mut want: Vec<&str> = Line::ALL
        .iter()
        .filter(|&&line| line != Line::Dlr)
        .map(|line| line.id())
        .collect();
    want.sort_unstable();
    assert_eq!(ids, want);
    let map = worst(&entries);
    assert_eq!(map.len(), Line::ALL.len() - 1);
    assert!(!map.contains_key(&Line::Dlr));
    assert_eq!(map[&Line::District].description, "Minor Delays");
    assert_eq!(map[&Line::Windrush].description, "Minor Delays");
    assert_eq!(map[&Line::Elizabeth].description, "Good Service");
    assert_eq!(map[&Line::Windrush].reasons.len(), 1);
}

#[test]
fn failure_keeps_last_good_status() {
    let at = Timestamp::UNIX_EPOCH;
    let mut state = StatusState::default();
    assert!(state.fetched_at().is_none());
    state.apply(Ok(fixture("status_edge.json")), at);
    let later = at + SignedDuration::from_secs(120);
    state.apply(Err("timeout".to_owned()), later);
    assert_eq!(state.describe(Line::Bakerloo), "Part Closure");
    assert_eq!(state.fetched_at(), Some(at));
    assert_eq!(state.last_error(), Some("timeout"));
    state.apply(Ok(Vec::new()), later);
    assert!(state.last_error().is_none());
    assert_eq!(state.describe(Line::Bakerloo), "Unknown");
}

#[test]
fn stale_after_two_missed_polls() {
    let at = Timestamp::UNIX_EPOCH;
    let mut state = StatusState::default();
    assert!(!state.is_stale(at), "nothing to be stale yet");
    state.apply(Ok(Vec::new()), at);
    assert!(!state.is_stale(at + STATUS_STALE_AFTER));
    assert!(state.is_stale(at + STATUS_STALE_AFTER + SignedDuration::from_secs(1)));
    assert_eq!(STATUS_STALE_AFTER, SignedDuration::from_secs(240));
}
