//! Data and logic for the live Tube map, with no GPUI dependency.
//!
//! This crate turns TfL's open data into a model of the Underground network and, in later
//! milestones, into estimated train positions. Everything here is plain Rust so it tests fast.

mod error;
mod geo;
mod line;
mod network;
mod tfl;

pub use error::{DataError, TflError};
pub use geo::{
    LatLon, MAX_LATITUDE, MAX_ZOOM, MIN_ZOOM, ScreenPx, TILE_SIZE, Viewport, WorldPx, project,
    unproject,
};
pub use line::Line;
pub use network::{Edge, Network, Station, StationId, parse_line_strings};
pub use tfl::{
    APP_KEY_ENV, Client, Direction, RouteSequence, StopPoint, StopPointSequence,
    parse_route_sequence,
};
