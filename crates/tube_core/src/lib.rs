//! Data and logic for the live Tube map, with no GPUI dependency.
//!
//! This crate turns TfL's open data into a model of the network (the Tube, the Elizabeth line and
//! the Overground) and estimated train positions. Everything here is plain Rust so it tests fast.

mod error;
mod follow;
mod geo;
mod hit;
mod hubs;
mod labels;
mod line;
mod location;
mod motion;
mod names;
mod network;
mod osm;
mod paths;
mod snapshot;
mod status;
pub mod strands;
mod tfl;
mod tiles;
mod track;
mod trains;

pub use error::{DataError, TflError, TileError};
pub use follow::{CHASE_EASE_S, CHASE_JUMP_PX, Chase, FOLLOW_MAX_MISSES, Follow};
pub use geo::{
    LatLon, MAX_LATITUDE, MAX_ZOOM, MIN_ZOOM, ScreenPx, TILE_SIZE, TileId, TileRect, Viewport,
    WorldPx, project, simplify, unproject,
};
pub use hit::{Countdown, DUE_BELOW_S, Hit, STATION_HIT_PX, TRAIN_HIT_PX, nearest};
pub use hubs::hub_links;
pub use labels::{
    CAPSULE_RADIUS, DUP_M, FONT_PX, LINE_HEIGHT, LabelParams, LabelSize, LabelSizes, LevelInput,
    MAX_LABEL_LEVEL, MIN_LABEL_LEVEL, PAD, Placed, Placement, S_MAX, Sector, Slot, StationInput,
    StrandInput, hidden_twins, hidden_twins_among, hits_capsule, importance, order_key,
    overlap_interval, place_level,
};
pub use line::{Line, Mode};
pub use location::{Location, parse_location};
pub use motion::{EASE, Motion, match_trains};
pub use names::{NameIndex, display_destination, display_name, normalise};
pub use network::{Edge, Network, Station, StationId, everyday_name, parse_line_strings};
pub use osm::{
    OsmRoute, OsmSnapshot, OsmStop, OsmWay, line_from_tags, parse_full_relation, parse_route_ids,
    routes_query,
};
pub use paths::{Geometry, point_along};
pub use snapshot::{LiveState, LiveStatus, STALE_AFTER};
pub use status::{
    LineState, LineStatusEntry, STATUS_STALE_AFTER, StatusItem, StatusState, UNKNOWN_STATUS,
    badness, parse_line_status, worst,
};
pub use strands::{
    Capsule, Corridor, CorridorId, Layout, Node, Piece, SLOT_ORDER, StrandLevel, StrandParams,
    StrandVertex, Topology, build_level, may_share, zoom_level,
};
pub use tfl::{
    APP_KEY_ENV, Client, Direction, Prediction, RouteSequence, StopPoint, StopPointSequence,
    arrivals_path, parse_predictions, parse_route_sequence, status_path,
};
pub use tiles::{
    BACKOFF_MAX, BACKOFF_START, DEFAULT_TILE_LIFETIME, DISK_CACHE_MAX_BYTES, DiskCache,
    FetchOutcome, FetchQueue, FetchResult, Freshness, Lru, MAX_IN_FLIGHT, PRUNE_EXPIRED_AFTER,
    Pruned, RETRY_AFTER_MAX, TILE_URL, TileClient, TileMeta, freshness, is_png, parse_retry_after,
    tile_url,
};
pub use track::{
    Curve, DETOUR_RATIO, DETOUR_STATION_M, EdgeReport, Fallback, MAX_SNAP_SHARE, Outcome,
    RATIO_SLACK, SNAP_MAX_M, STOP_MATCH_M, Snap, TERMINUS_STOP_M, Track, chain_ways, curve_network,
    distance_m, warp_join,
};
pub use trains::{
    DLR_NO_THROUGH, DLR_ONE_WAY, RAIL_HORIZON_S, Stop, TRIP_GAP_S, TrackPos, Train, group_trains,
    place, progress_after_leaving, progress_between,
};
