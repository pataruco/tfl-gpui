//! The latest live data, and whether it can be trusted.

use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::Prediction;

/// How old the last good data may get before it's shown as stale: three missed 30-second polls.
pub const STALE_AFTER: SignedDuration = SignedDuration::from_secs(90);

/// How trustworthy the data on screen is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStatus {
    /// Nothing has arrived yet.
    Waiting,
    /// The last poll succeeded within [`STALE_AFTER`].
    Fresh,
    /// No successful poll for longer than [`STALE_AFTER`]; the last data is still shown.
    Stale,
    /// The last poll succeeded but no trains are running (night, closures).
    NoTrains,
}

impl fmt::Display for LiveStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Waiting => "Waiting for data…",
            Self::Fresh => "Live",
            Self::Stale => "Stale",
            Self::NoTrains => "No trains running",
        })
    }
}

/// The last successful set of predictions, when it arrived, and the latest error if any.
#[derive(Debug, Clone, Default)]
pub struct LiveState {
    predictions: Vec<Prediction>,
    fetched_at: Option<Timestamp>,
    last_error: Option<String>,
}

impl LiveState {
    /// Records the result of a poll made at `now`. A failure keeps the previous predictions.
    pub fn apply(&mut self, result: Result<Vec<Prediction>, String>, now: Timestamp) {
        match result {
            Ok(predictions) => {
                self.predictions = predictions;
                self.fetched_at = Some(now);
                self.last_error = None;
            }
            Err(error) => self.last_error = Some(error),
        }
    }

    /// Returns the last good predictions (empty before the first success).
    #[must_use]
    pub fn predictions(&self) -> &[Prediction] {
        &self.predictions
    }

    /// Returns when the last good predictions arrived.
    #[must_use]
    pub fn fetched_at(&self) -> Option<Timestamp> {
        self.fetched_at
    }

    /// Returns the error from the latest poll, if it failed.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Returns how trustworthy the data is at `now`.
    #[must_use]
    pub fn status(&self, now: Timestamp) -> LiveStatus {
        match self.fetched_at {
            None => LiveStatus::Waiting,
            Some(at) if now.duration_since(at) > STALE_AFTER => LiveStatus::Stale,
            Some(_) if self.predictions.is_empty() => LiveStatus::NoTrains,
            Some(_) => LiveStatus::Fresh,
        }
    }
}
