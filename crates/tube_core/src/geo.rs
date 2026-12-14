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

/// Most zoomed-out level allowed: all of Greater London (Amersham to Upminster) still fits in a
/// laptop-sized window. Lower would mostly show empty background.
pub const MIN_ZOOM: f64 = 10.0;

/// Most zoomed-in level allowed: a single platform-length of track fills the window. OSM's
/// standard tiles (milestone M11) only go to 19, and past 17 the straight TfL segments look wrong.
pub const MAX_ZOOM: f64 = 17.0;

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

    /// Moves the map by `(dx, dy)` window pixels, as if dragged: what was under the pointer
    /// stays under it.
    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        let c = project(self.center, self.zoom);
        self.center = unproject(
            WorldPx {
                x: c.x - dx,
                y: c.y - dy,
            },
            self.zoom,
        );
    }

    /// Zooms by `delta` levels (positive zooms in) keeping the point under `anchor` still.
    /// The result is clamped to [`MIN_ZOOM`]..=[`MAX_ZOOM`].
    pub fn zoom_around(&mut self, anchor: ScreenPx, delta: f64) {
        let under = self.to_latlon(anchor);
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
        let drifted = self.to_screen(under);
        self.pan_by(anchor.x - drifted.x, anchor.y - drifted.y);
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

/// Simplifies a polyline with the Douglas–Peucker algorithm and returns the indices it keeps.
///
/// Every dropped point lies within `tolerance` of the simplified line, measured in the same units
/// as the points (world pixels, so a tolerance means "this many pixels at that zoom"). The first
/// and last points are always kept, so joined paths stay joined. Distances are to the simplified
/// *segment*, not the infinite line through it, so a loop whose ends meet keeps its shape.
#[must_use]
pub fn simplify(points: &[WorldPx], tolerance: f64) -> Vec<usize> {
    let n = points.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0, n - 1)];
    while let Some((start, end)) = stack.pop() {
        let farthest = (start + 1..end)
            .map(|k| (k, segment_distance(points[k], points[start], points[end])))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((k, distance)) = farthest
            && distance > tolerance
        {
            keep[k] = true;
            stack.push((start, k));
            stack.push((k, end));
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

/// Distance from `p` to the segment from `a` to `b`.
fn segment_distance(p: WorldPx, a: WorldPx, b: WorldPx) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_sq = dx * dx + dy * dy;
    let t = if length_sq == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length_sq).clamp(0.0, 1.0)
    };
    (p.x - (a.x + t * dx)).hypot(p.y - (a.y + t * dy))
}

/// Serde helpers that store a [`LatLon`] as a compact `[lat, lon]` pair, which keeps the
/// committed data files a fraction of the size of `{"lat": …, "lon": …}` objects.
pub(crate) mod pair {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::LatLon;

    /// Converts to a `[lat, lon]` pair.
    pub(crate) fn to(ll: LatLon) -> [f64; 2] {
        [ll.lat, ll.lon]
    }

    /// Converts from a `[lat, lon]` pair.
    pub(crate) fn from([lat, lon]: [f64; 2]) -> LatLon {
        LatLon { lat, lon }
    }

    /// Serializes one point as a pair (`#[serde(with = "pair")]`).
    pub(crate) fn serialize<S: Serializer>(ll: &LatLon, s: S) -> Result<S::Ok, S::Error> {
        to(*ll).serialize(s)
    }

    /// Deserializes one point from a pair.
    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<LatLon, D::Error> {
        <[f64; 2]>::deserialize(d).map(from)
    }

    /// The same for a list of points (`#[serde(with = "pair::list")]`).
    pub(crate) mod list {
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        use super::{LatLon, from, to};

        /// Serializes points as a list of pairs.
        pub(crate) fn serialize<S: Serializer>(points: &[LatLon], s: S) -> Result<S::Ok, S::Error> {
            let pairs: Vec<[f64; 2]> = points.iter().copied().map(to).collect();
            pairs.serialize(s)
        }

        /// A point as either a pair or a `{"lat": …, "lon": …}` object, the form files written
        /// before milestone M6 use.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Point {
            Pair([f64; 2]),
            Object(LatLon),
        }

        /// Deserializes points from a list of pairs (or of objects).
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Vec<LatLon>, D::Error> {
            let points = Vec::<Point>::deserialize(d)?;
            Ok(points
                .into_iter()
                .map(|p| match p {
                    Point::Pair(pair) => from(pair),
                    Point::Object(ll) => ll,
                })
                .collect())
        }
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

    fn london_at(zoom: f64) -> Viewport {
        Viewport {
            center: CENTRAL_LONDON,
            zoom,
            width: 1200.0,
            height: 800.0,
        }
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut viewport = london_at(12.0);
        let anchor = ScreenPx { x: 300.0, y: 200.0 };
        let under = viewport.to_latlon(anchor);
        viewport.zoom_around(anchor, 1.5);
        assert!(close(viewport.zoom, 13.5, 1e-12));
        let after = viewport.to_screen(under);
        assert!(
            close(after.x, anchor.x, 0.5) && close(after.y, anchor.y, 0.5),
            "{after:?}"
        );
    }

    #[test]
    fn zoom_clamps() {
        let mut viewport = london_at(16.0);
        viewport.zoom_around(ScreenPx { x: 600.0, y: 400.0 }, 10.0);
        assert!(close(viewport.zoom, MAX_ZOOM, 1e-12));
        let mut viewport = london_at(11.0);
        viewport.zoom_around(ScreenPx { x: 600.0, y: 400.0 }, -10.0);
        assert!(close(viewport.zoom, MIN_ZOOM, 1e-12));
    }

    #[test]
    fn pan_round_trip() {
        let mut viewport = london_at(12.0);
        viewport.pan_by(37.0, -12.0);
        assert!(
            !close(viewport.center.lon, CENTRAL_LONDON.lon, 1e-6),
            "pan should move"
        );
        viewport.pan_by(-37.0, 12.0);
        assert!(close(viewport.center.lat, CENTRAL_LONDON.lat, 1e-9));
        assert!(close(viewport.center.lon, CENTRAL_LONDON.lon, 1e-9));
    }

    #[test]
    fn pan_moves_map_with_the_pointer() {
        // Dragging right by 100 px moves what was under the pointer 100 px right.
        let mut viewport = london_at(12.0);
        let before = viewport.to_screen(CENTRAL_LONDON);
        viewport.pan_by(100.0, 0.0);
        let after = viewport.to_screen(CENTRAL_LONDON);
        assert!(close(after.x - before.x, 100.0, 1e-6) && close(after.y, before.y, 1e-6));
    }

    fn px(points: &[(f64, f64)]) -> Vec<WorldPx> {
        points.iter().map(|&(x, y)| WorldPx { x, y }).collect()
    }

    #[test]
    fn simplify_keeps_endpoints_and_drops_points_within_tolerance() {
        // A gentle wobble under 1 px collapses to the two ends.
        let wobble = px(&[(0.0, 0.0), (10.0, 0.4), (20.0, -0.3), (30.0, 0.0)]);
        assert_eq!(simplify(&wobble, 1.0), vec![0, 3]);
        // A right-angle corner keeps its corner; the 0.4 px wobbles either side go.
        let corner = px(&[
            (0.0, 0.0),
            (10.0, 0.4),
            (20.0, 0.0),
            (19.6, 10.0),
            (20.0, 20.0),
        ]);
        assert_eq!(simplify(&corner, 1.0), vec![0, 2, 4]);
    }

    #[test]
    fn simplify_keeps_short_paths_whole() {
        assert_eq!(simplify(&px(&[(0.0, 0.0), (5.0, 5.0)]), 1.0), vec![0, 1]);
        assert_eq!(simplify(&[], 1.0), Vec::<usize>::new());
    }

    #[test]
    fn simplify_keeps_a_loop_whose_ends_meet() {
        // Measured against the segment (here a single point), the far side of the loop survives.
        let ring = px(&[
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
        ]);
        let kept = simplify(&ring, 1.0);
        assert!(kept.len() >= 3, "kept {kept:?}");
        assert_eq!((kept[0], kept[kept.len() - 1]), (0, 4));
    }
}
