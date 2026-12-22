//! The TfL Unified API: response types and a small blocking client.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Deserializer};

use crate::{DataError, Line, LineStatusEntry, Mode, TflError};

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
    /// Where the train is now, as free text; see [`crate::parse_location`]. Always blank on the
    /// Elizabeth line and the Overground.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub current_location: String,
    /// Seconds from when TfL made the prediction until the train is due. The Tube predicts
    /// about half an hour ahead, the Elizabeth line and the Overground up to two hours.
    #[serde(default)]
    pub time_to_station: Option<i64>,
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
    /// The top of the station's `StopPoint` tree: a hub id such as `"HUBPAD"` for a station inside
    /// an interchange complex, otherwise the station itself or its parent.
    #[serde(default, rename = "topMostParentId")]
    pub top_most_parent_id: Option<String>,
}

/// Parses a route sequence from JSON text, such as a saved fixture.
///
/// # Errors
///
/// Returns a [`DataError`] if the text isn't a route sequence.
pub fn parse_route_sequence(json: &str) -> Result<RouteSequence, DataError> {
    serde_json::from_str(json).map_err(|e| DataError::json("a TfL route sequence", e))
}

/// The path of the line status request for every mode on the map:
/// `/Line/Mode/tube,dlr,elizabeth-line,overground/Status`.
#[must_use]
pub fn status_path() -> String {
    let modes: Vec<&str> = Mode::ALL.iter().map(|mode| mode.id()).collect();
    format!("/Line/Mode/{}/Status", modes.join(","))
}

/// The path of the arrivals request for `lines`: `/Line/bakerloo,central,…/Arrivals`.
#[must_use]
pub fn arrivals_path(lines: &[Line]) -> String {
    let ids: Vec<&str> = lines.iter().map(|line| line.id()).collect();
    format!("/Line/{}/Arrivals", ids.join(","))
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

    /// Fetches the route sequence of `line` in `direction` as TfL's JSON text, for saving; see
    /// [`parse_route_sequence`].
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails.
    pub fn route_sequence_json(
        &self,
        line: Line,
        direction: Direction,
    ) -> Result<String, TflError> {
        let path = format!("/Line/{}/Route/Sequence/{}", line.id(), direction.as_str());
        self.get_text(&path)
    }

    /// Fetches live arrival predictions for `lines` in one request (`/Line/{ids}/Arrivals`).
    ///
    /// For all 19 lines that's about 8,700 predictions (some 250 of them the DLR's): ~330 KB
    /// gzipped, ~8 MB of JSON. Half are Elizabeth line and Overground predictions more than 30 minutes ahead, which
    /// [`crate::group_trains`] drops; TfL has no way to leave them out of the response.
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails or the response isn't a list of predictions.
    pub fn arrivals(&self, lines: &[Line]) -> Result<Vec<Prediction>, TflError> {
        self.get_json(&arrivals_path(lines))
    }

    /// Fetches the current status of every line of every mode on the map in one request
    /// (`/Line/Mode/tube,dlr,elizabeth-line,overground/Status`): 19 lines, about 1.2 KB gzipped.
    ///
    /// # Errors
    ///
    /// Returns a [`TflError`] if the request fails or the response isn't a list of line
    /// statuses.
    pub fn line_status(&self) -> Result<Vec<LineStatusEntry>, TflError> {
        self.get_json(&status_path())
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, TflError> {
        let body = self.get_text(path)?;
        serde_json::from_str(&body).map_err(|e| TflError::json(format!("{BASE_URL}{path}"), e))
    }

    fn get_text(&self, path: &str) -> Result<String, TflError> {
        let url = format!("{BASE_URL}{path}");
        let mut request = self.agent.get(&url);
        if let Some(key) = &self.app_key {
            request = request.query("app_key", key);
        }
        request
            .call()
            .and_then(|mut response| response.body_mut().read_to_string())
            .map_err(|e| TflError::http(&url, e))
    }
}
