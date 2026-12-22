//! Line status from TfL ([`crate::status_path`]): each line's worst current status, and how
//! fresh it is.
//!
//! TfL's severity codes are not ordered by how bad they are: 0 is "Special Service", 10 "Good
//! Service" and 20 "Service Closed". [`badness`] ranks them, and [`worst`] uses that ranking.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::{DataError, Line};

/// What the panel shows for a line with no status from TfL.
pub const UNKNOWN_STATUS: &str = "Unknown";

/// How old the last good status may get before it's shown as stale: two missed 120-second
/// polls.
pub const STATUS_STALE_AFTER: SignedDuration = SignedDuration::from_secs(240);

/// One line in the line status response ([`crate::status_path`]). Only the fields this app uses are kept;
/// unknown fields are ignored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineStatusEntry {
    /// TfL line id, such as `"hammersmith-city"`.
    pub id: String,
    /// The line's current statuses; usually one, sometimes several.
    #[serde(default)]
    pub line_statuses: Vec<StatusItem>,
}

/// One status of a line, such as "Minor Delays" with its reason.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusItem {
    /// TfL's severity code, 0 to 20; see [`badness`].
    pub status_severity: i32,
    /// The status as TfL words it, such as `"Severe Delays"`.
    pub status_severity_description: String,
    /// Why, as free text. Missing for Good Service.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Parses a line status response from JSON text, such as a saved fixture.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't a list of line statuses.
pub fn parse_line_status(json: &str) -> Result<Vec<LineStatusEntry>, DataError> {
    serde_json::from_str(json).map_err(|e| DataError::json("TfL line status", e))
}

/// Returns how bad TfL severity code `severity` is: higher is worse, 0 is Good Service.
///
/// A code this table doesn't know ranks 25: worse than information, better than delays.
#[must_use]
pub const fn badness(severity: i32) -> u8 {
    match severity {
        1 | 16 | 20 => 100, // Closed, Not Running, Service Closed
        2 => 90,            // Suspended
        4 => 80,            // Planned Closure
        3 => 75,            // Part Suspended
        5 | 11 => 70,       // Part Closure, Part Closed
        6 => 60,            // Severe Delays
        8 | 15 => 50,       // Bus Service, Diverted
        7 => 40,            // Reduced Service
        9 | 17 => 30,       // Minor Delays, Issues Reported
        0 | 12 | 14 => 20,  // Special Service, Exit Only, Change of frequency
        13 | 19 => 10,      // No Step Free Access, Information
        10 | 18 => 0,       // Good Service, No Issues
        _ => 25,
    }
}

/// A line's worst current status and every reason TfL gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineState {
    /// TfL's severity code of the worst status.
    pub severity: i32,
    /// The worst status as TfL words it.
    pub description: String,
    /// The reasons of all the line's statuses: trimmed, not blank, no repeats, in order.
    pub reasons: Vec<String>,
}

/// Returns each line's worst status by [`badness`]; on a tie the first one wins.
///
/// Every entry counts, whatever its validity periods say: TfL's `isNow` can be false for a
/// closure in force. Ids that aren't Tube lines are ignored; lines TfL leaves out are absent.
#[must_use]
pub fn worst(entries: &[LineStatusEntry]) -> BTreeMap<Line, LineState> {
    let mut map: BTreeMap<Line, LineState> = BTreeMap::new();
    for entry in entries {
        let Some(line) = Line::from_id(&entry.id) else {
            continue;
        };
        for item in &entry.line_statuses {
            let state = map.entry(line).or_insert_with(|| LineState {
                severity: item.status_severity,
                description: item.status_severity_description.clone(),
                reasons: Vec::new(),
            });
            if badness(item.status_severity) > badness(state.severity) {
                state.severity = item.status_severity;
                state
                    .description
                    .clone_from(&item.status_severity_description);
            }
            if let Some(reason) = item.reason.as_deref().map(str::trim)
                && !reason.is_empty()
                && !state.reasons.iter().any(|r| r == reason)
            {
                state.reasons.push(reason.to_owned());
            }
        }
    }
    map
}

/// The last good line statuses, when they arrived, and the latest error if any.
#[derive(Debug, Clone, Default)]
pub struct StatusState {
    lines: BTreeMap<Line, LineState>,
    fetched_at: Option<Timestamp>,
    last_error: Option<String>,
}

impl StatusState {
    /// Records the result of a poll made at `now`. A failure keeps the previous statuses.
    pub fn apply(&mut self, result: Result<Vec<LineStatusEntry>, String>, now: Timestamp) {
        match result {
            Ok(entries) => {
                self.lines = worst(&entries);
                self.fetched_at = Some(now);
                self.last_error = None;
            }
            Err(error) => self.last_error = Some(error),
        }
    }

    /// Returns each line's last good status.
    #[must_use]
    pub fn lines(&self) -> &BTreeMap<Line, LineState> {
        &self.lines
    }

    /// Returns `line`'s last good status, if TfL gave one.
    #[must_use]
    pub fn line(&self, line: Line) -> Option<&LineState> {
        self.lines.get(&line)
    }

    /// Returns the text to show for `line`: its worst status, or [`UNKNOWN_STATUS`].
    #[must_use]
    pub fn describe(&self, line: Line) -> &str {
        self.line(line)
            .map_or(UNKNOWN_STATUS, |state| state.description.as_str())
    }

    /// Returns when the last good statuses arrived.
    #[must_use]
    pub fn fetched_at(&self) -> Option<Timestamp> {
        self.fetched_at
    }

    /// Returns the error from the latest poll, if it failed.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Whether the last good statuses are older than [`STATUS_STALE_AFTER`] at `now`. `false`
    /// before the first success: then there is nothing to be stale.
    #[must_use]
    pub fn is_stale(&self, now: Timestamp) -> bool {
        self.fetched_at
            .is_some_and(|at| now.duration_since(at) > STATUS_STALE_AFTER)
    }
}
