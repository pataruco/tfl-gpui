//! The TfL Unified API: response types and a small blocking client.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Deserializer};

use crate::{DataError, Line, LineStatusEntry, TflError};

/// One arrival prediction from `/Line/{ids}/Arrivals`: a train expected at a station.
///
/// A train appears once per upcoming station; see [`crate::group_trains`]. Only the fields this
/// app uses are kept.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prediction {
    /// Prediction id; stays the same across refreshes, so it can match trains between polls.
    pub id: String,
    /// TfL's train number. Not unique: lines reuse numbers, and "000" means unknown.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub vehicle_id: String,
    /// NaPTAN id of the station this prediction is for.
    pub naptan_id: String,
    /// Full name of that station, such as `"Oxford Circus Underground Station"`.
    pub station_name: String,
    /// TfL line id; occasionally the wrong sub-surface line.
    pub line_id: String,
    /// Platform, such as `"Northbound - Platform 1"`.
    #[serde(default)]
    pub platform_name: Option<String>,
    /// NaPTAN id of where the train terminates, when TfL knows.
    #[serde(default)]
    pub destination_naptan_id: Option<String>,
    /// Name of where the train terminates, when TfL knows.
    #[serde(default)]
    pub destination_name: Option<String>,
    /// Direction text such as `"Walthamstow Central"` or `"Check Front of Train"`.
    #[serde(default)]
    pub towards: Option<String>,
    /// Where the train is now, as free text; see [`crate::parse_location`].
    #[serde(default, deserialize_with = "null_as_empty")]
    pub current_location: String,
    /// When the train is expected at this station.
    pub expected_arrival: Timestamp,
}

/// Reads a JSON string that may be `null` as an empty string.
fn null_as_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

/// Parses arrival predictions from JSON text, such as a saved fixture.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't a list of predictions.
pub fn parse_predictions(json: &str) -> Result<Vec<Prediction>, DataError> {
    serde_json::from_str(json).map_err(|e| DataError::json("TfL arrival predictions", e))
}

/// Root of the TfL Unified API.
const BASE_URL: &str = "https://api.tfl.gov.uk";

/// How long a single request may take before it's abandoned.
///
/// The biggest response we fetch (all arrivals, ~170 KB gzipped) normally takes well under a
/// second; 30 s leaves room for a slow network without hanging a poll loop forever.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Environment variable holding an optional TfL `app_key` (raises the rate limit to 500/min).
pub const APP_KEY_ENV: &str = "TFL_APP_KEY";

/// Which way along a line a route sequence runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// TfL's "inbound" direction.
    Inbound,
    /// TfL's "outbound" direction.
    Outbound,
}

impl Direction {
    /// Both directions.
    pub const ALL: [Self; 2] = [Self::Inbound, Self::Outbound];

    /// Returns the direction as it appears in TfL URLs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
        }
    }
}

/// Response of `GET /Line/{id}/Route/Sequence/{direction}`; only the fields this app uses.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteSequence {
    /// TfL line id, such as `"victoria"`.
    pub line_id: String,
    /// Each entry is a JSON array of polylines, still encoded as a string: `"[[[lon,lat],…]]"`.
    pub line_strings: Vec<String>,
    /// The line's stops, one sequence per stretch between branch points.
    pub stop_point_sequences: Vec<StopPointSequence>,
}

/// An ordered run of stops between two branch points.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopPointSequence {
    /// This sequence's id within the route.
    pub branch_id: u32,
    /// Sequences that continue from this one's last stop.
    #[serde(default)]
    pub next_branch_ids: Vec<u32>,
    /// The stops, in travel order.
    pub stop_point: Vec<StopPoint>,
}

/// A station as it appears in a stop-point sequence.
#[derive(Debug, Clone, Deserialize)]
pub struct StopPoint {
    /// NaPTAN id, such as `"940GZZLUOXC"`.
    pub id: String,
    /// Full name, such as `"Oxford Circus Underground Station"`.
    pub name: String,
    /// Latitude in degrees.
    pub lat: f64,
    /// Longitude in degrees.
    pub lon: f64,
}

/// Parses a route sequence from JSON text, such as a saved fixture.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't a route sequence.
pub fn parse_route_sequence(json: &str) -> Result<RouteSequence, DataError> {
    serde_json::from_str(json).map_err(|e| DataError::json("a TfL route sequence", e))
}

/// A blocking client for the TfL Unified API.
///
/// Sends the given User-Agent, accepts gzip (ureq decompresses it) and adds `app_key` when one is
/// set. Cheap to clone; clones share one connection pool.
#[derive(Debug, Clone)]
pub struct Client {
    agent: ureq::Agent,
    app_key: Option<String>,
}

impl Client {
    /// Creates a client that identifies itself as `user_agent`, using `app_key` if given.
    #[must_use]
    pub fn new(user_agent: &str, app_key: Option<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(user_agent)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        Self { agent, app_key }
    }

    /// Creates a client, reading the optional `app_key` from [`APP_KEY_ENV`].
    #[must_use]
    pub fn from_env(user_agent: &str) -> Self {
        let app_key = std::env::var(APP_KEY_ENV)
            .ok()
            .filter(|key| !key.is_empty());
        Self::new(user_agent, app_key)
    }

    /// Fetches the route sequence of `line` in `direction`.
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails or the response isn't a route sequence.
    pub fn route_sequence(
        &self,
        line: Line,
        direction: Direction,
    ) -> Result<RouteSequence, TflError> {
        let path = format!("/Line/{}/Route/Sequence/{}", line.id(), direction.as_str());
        self.get_json(&path)
    }

    /// Fetches live arrival predictions for `lines` in one request (`/Line/{ids}/Arrivals`).
    ///
    /// For all 11 lines that's about 4,000 predictions, ~170 KB gzipped.
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails or the response isn't a list of predictions.
    pub fn arrivals(&self, lines: &[Line]) -> Result<Vec<Prediction>, TflError> {
        let ids: Vec<&str> = lines.iter().map(|line| line.id()).collect();
        self.get_json(&format!("/Line/{}/Arrivals", ids.join(",")))
    }

    /// Fetches every Tube line's current status (`/Line/Mode/tube/Status`), about 1.3 KB
    /// gzipped.
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails or the response isn't a list of line
    /// statuses.
    pub fn line_status(&self) -> Result<Vec<LineStatusEntry>, TflError> {
        self.get_json("/Line/Mode/tube/Status")
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, TflError> {
        let url = format!("{BASE_URL}{path}");
        let mut request = self.agent.get(&url);
        if let Some(key) = &self.app_key {
            request = request.query("app_key", key);
        }
        let body = request
            .call()
            .and_then(|mut response| response.body_mut().read_to_string())
            .map_err(|e| TflError::http(&url, e))?;
        serde_json::from_str(&body).map_err(|e| TflError::json(&url, e))
    }
}
