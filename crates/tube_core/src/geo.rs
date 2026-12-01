//! Geographic coordinates and the Web Mercator projection used by web maps.
//!
//! At zoom `z` the whole world is a square `TILE_SIZE · 2^z` pixels wide ("world pixels"); a
//! [`Viewport`] then shifts world pixels so its centre lands in the middle of the window. Zoom can
//! be fractional, which is what makes smooth zooming work.

use std::f64::consts::PI;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Width of one map tile in pixels, the standard for OpenStreetMap-style tiles.
///
/// Changing it would misalign the street tiles added in milestone M11, which are 256 px.
pub const TILE_SIZE: f64 = 256.0;

/// Furthest latitude Web Mercator can show; beyond it the projection runs off to infinity.
///
/// The exact limit is 85.05112878°; 85.0511 is the value web maps conventionally clamp to.
pub const MAX_LATITUDE: f64 = 85.0511;

/// A point in world pixels at some zoom: (0, 0) is the north-west corner of the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldPx {
    /// Pixels east of the antimeridian.
    pub x: f64,
    /// Pixels south of the top edge.
    pub y: f64,
}

/// A point in window pixels: (0, 0) is the map's top-left corner, y grows downwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPx {
    /// Pixels from the left edge.
    pub x: f64,
    /// Pixels from the top edge.
    pub y: f64,
}

/// Projects `ll` to world pixels at `zoom`, clamping latitude to ±[`MAX_LATITUDE`].
#[must_use]
pub fn project(ll: LatLon, zoom: f64) -> WorldPx {
    let world = world_size(zoom);
    let lat = ll.lat.clamp(-MAX_LATITUDE, MAX_LATITUDE).to_radians();
    let x = (ll.lon + 180.0) / 360.0;
    let y = (1.0 - lat.tan().asinh() / PI) / 2.0;
    WorldPx {
        x: x * world,
        y: y * world,
    }
}

/// Converts world pixels at `zoom` back to latitude and longitude; the inverse of [`project`].
#[must_use]
pub fn unproject(p: WorldPx, zoom: f64) -> LatLon {
    let world = world_size(zoom);
    let lon = p.x / world * 360.0 - 180.0;
    let lat = (PI * (1.0 - 2.0 * p.y / world)).sinh().atan().to_degrees();
    LatLon { lat, lon }
}

/// Width of the whole world in pixels at `zoom`.
fn world_size(zoom: f64) -> f64 {
    TILE_SIZE * zoom.exp2()
}

/// The part of the map shown in a window: where it's centred, how far it's zoomed, and its size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// The point shown in the middle of the window.
    pub center: LatLon,
    /// Web Mercator zoom; may be fractional.
    pub zoom: f64,
    /// Window width in pixels.
    pub width: f64,
    /// Window height in pixels.
    pub height: f64,
}

impl Viewport {
    /// Creates the viewport that shows the box from `sw` to `ne` as large as fits in the window.
    #[must_use]
    pub fn fit(sw: LatLon, ne: LatLon, width: f64, height: f64) -> Self {
        let (a, b) = (project(sw, 0.0), project(ne, 0.0));
        let span_x = (b.x - a.x).abs().max(f64::EPSILON);
        let span_y = (b.y - a.y).abs().max(f64::EPSILON);
        let zoom = (width / span_x).min(height / span_y).log2();
        let middle = WorldPx {
            x: f64::midpoint(a.x, b.x),
            y: f64::midpoint(a.y, b.y),
        };
        Self {
            center: unproject(middle, 0.0),
            zoom,
            width,
            height,
        }
    }

    /// Converts a latitude/longitude to window pixels.
    #[must_use]
    pub fn to_screen(&self, ll: LatLon) -> ScreenPx {
        let p = project(ll, self.zoom);
        let c = project(self.center, self.zoom);
        ScreenPx {
            x: p.x - c.x + self.width / 2.0,
            y: p.y - c.y + self.height / 2.0,
        }
    }

    /// Converts window pixels to a latitude/longitude; the inverse of [`Viewport::to_screen`].
    #[must_use]
    pub fn to_latlon(&self, p: ScreenPx) -> LatLon {
        let c = project(self.center, self.zoom);
        let world = WorldPx {
            x: p.x - self.width / 2.0 + c.x,
            y: p.y - self.height / 2.0 + c.y,
        };
        unproject(world, self.zoom)
    }
}

/// A WGS84 latitude/longitude pair in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LatLon {
    /// Latitude in degrees, positive north.
    pub lat: f64,
    /// Longitude in degrees, positive east.
    pub lon: f64,
}

impl fmt::Display for LatLon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({:.6}, {:.6})", self.lat, self.lon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CENTRAL_LONDON: LatLon = LatLon {
        lat: 51.5074,
        lon: -0.1278,
    };

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn world_origin() {
        let p = project(LatLon { lat: 0.0, lon: 0.0 }, 0.0);
        assert_eq!(p, WorldPx { x: 128.0, y: 128.0 });
    }

    #[test]
    fn central_london_z12() {
        let p = project(CENTRAL_LONDON, 12.0);
        assert!(close(p.x, 523_915.756, 0.001), "x = {}", p.x);
        assert!(close(p.y, 348_678.282, 0.001), "y = {}", p.y);
        assert_eq!((p.x / TILE_SIZE).floor(), 2046.0);
        assert_eq!((p.y / TILE_SIZE).floor(), 1362.0);
    }

    #[test]
    fn round_trip() {
        let back = unproject(project(CENTRAL_LONDON, 12.0), 12.0);
        assert!(close(back.lat, CENTRAL_LONDON.lat, 1e-9));
        assert!(close(back.lon, CENTRAL_LONDON.lon, 1e-9));
    }

    #[test]
    fn clamps_poles() {
        let pole = project(
            LatLon {
                lat: 89.0,
                lon: 0.0,
            },
            0.0,
        );
        let limit = project(
            LatLon {
                lat: MAX_LATITUDE,
                lon: 0.0,
            },
            0.0,
        );
        assert_eq!(pole.y, limit.y);
    }

    #[test]
    fn fit_contains_bounds() {
        let sw = LatLon {
            lat: 51.40,
            lon: -0.61,
        };
        let ne = LatLon {
            lat: 51.71,
            lon: 0.25,
        };
        let viewport = Viewport::fit(sw, ne, 1200.0, 800.0);
        for corner in [
            sw,
            ne,
            LatLon {
                lat: sw.lat,
                lon: ne.lon,
            },
            LatLon {
                lat: ne.lat,
                lon: sw.lon,
            },
        ] {
            let s = viewport.to_screen(corner);
            assert!((0.0..=1200.0).contains(&s.x), "{corner} → x {}", s.x);
            assert!((0.0..=800.0).contains(&s.y), "{corner} → y {}", s.y);
        }
    }

    #[test]
    fn screen_round_trip() {
        let viewport = Viewport {
            center: CENTRAL_LONDON,
            zoom: 11.3,
            width: 1200.0,
            height: 800.0,
        };
        let p = ScreenPx { x: 310.0, y: 95.0 };
        let back = viewport.to_screen(viewport.to_latlon(p));
        assert!(close(back.x, p.x, 1e-6) && close(back.y, p.y, 1e-6));
        let centre = viewport.to_screen(CENTRAL_LONDON);
        assert!(close(centre.x, 600.0, 1e-9) && close(centre.y, 400.0, 1e-9));
    }
}
