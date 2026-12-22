//! Station names (milestone M8): where each name goes beside its capsule, from zoom 14, without
//! overlaps, interchanges first.
//!
//! Placement is pure and runs once per label size and set of visible lines, never on pan or
//! zoom. Each whole zoom level 14–17 is placed at its lower bound (scale s = 1), but every hard
//! test is exact over the whole level, s in [1, [`S_MAX`]]: a label keeps its pixel size and its
//! pixel offset from the station, while station centres scale by s, so two labels clear at
//! both ends of a level can still meet in between.
//!
//! The rules are numbered as in the spec's "Station names" section:
//!
//! - rule 3, display names: [`crate::display_name`];
//! - rule 4, importance and order: [`importance`], [`order_key`];
//! - rule 5, one name per interchange complex and per same-name pair: [`hidden_twins`];
//! - rules 6–13, one level: [`place_level`];
//! - rules 14–15, all levels top-down: [`Placement::compute`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::strands::Vec2;
use crate::{Geometry, Line, Network, Station, StationId, display_name, distance_m, zoom_level};

#[cfg(test)]
mod tests;

/// The first whole zoom level that draws names (rule 1).
pub const MIN_LABEL_LEVEL: u8 = 14;

/// The last whole zoom level placed; higher zooms use it.
pub const MAX_LABEL_LEVEL: u8 = 17;

/// The font size names are drawn at, in pixels (rule 2).
pub const FONT_PX: f64 = 11.0;

/// Padding inside a label's box on every side, in pixels (rule 2).
pub const PAD: f64 = 2.0;

/// Line height as a multiple of the font size (rule 2).
pub const LINE_HEIGHT: f64 = 1.25;

/// The scale at the top of a level, `2^0.999`: zoom z + 0.999 is drawn with level z's placement
/// scaled by this (rule 0).
pub const S_MAX: f64 = 1.998_614_185_980_905;

/// Outer radius of a capsule's dark stroke, in pixels (rule 7's R).
pub const CAPSULE_RADIUS: f64 = 3.25;

/// Stations sharing a display name and closer than this, in metres, get one label (rule 5).
pub const DUP_M: f64 = 500.0;

/// Main-line termini and big rail interchanges, by display name (rule 4).
const RAIL_HUBS: [&str; 11] = [
    "Paddington",
    "Marylebone",
    "Euston",
    "King's Cross St. Pancras",
    "Liverpool Street",
    "London Bridge",
    "Waterloo",
    "Victoria",
    "Charing Cross",
    "Cannon Street",
    "Stratford",
];

/// Slack in the exact overlap tests: rects that only touch don't collide (rules 8 and 11).
const EPS: f64 = 1e-6;

/// The scales ink is averaged over (rule 9).
const INK_SCALES: [f64; 3] = [1.0, std::f64::consts::SQRT_2, S_MAX];

/// Cell size of the strand-segment grid used to measure ink, in pixels.
const INK_CELL_PX: f64 = 128.0;

/// A label's box in pixels, padding included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LabelSize {
    /// Width: the shaped text plus `2 × PAD`.
    pub width: f64,
    /// Height: `font × LINE_HEIGHT + 2 × PAD`.
    pub height: f64,
}

impl LabelSize {
    /// Returns the box for text `text_width` pixels wide at `font_px` (rule 2).
    #[must_use]
    pub fn for_text(text_width: f64, font_px: f64) -> Self {
        Self {
            width: text_width + 2.0 * PAD,
            height: font_px * LINE_HEIGHT + 2.0 * PAD,
        }
    }
}

/// Label sizes per station: shaped by the app (GPUI) or computed by tests.
pub trait LabelSizes {
    /// Returns `station`'s label box, or `None` if it has no name to draw.
    fn size(&self, station: &StationId) -> Option<LabelSize>;
}

impl<S: std::hash::BuildHasher> LabelSizes for HashMap<StationId, LabelSize, S> {
    fn size(&self, station: &StationId) -> Option<LabelSize> {
        self.get(station).copied()
    }
}

/// A direction from a station: the angle 45k° counter-clockwise from east, with y up (rule 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sector {
    /// East, 0°.
    E,
    /// North-east, 45°.
    NE,
    /// North, 90°.
    N,
    /// North-west, 135°.
    NW,
    /// West, 180°.
    W,
    /// South-west, 225°.
    SW,
    /// South, 270°.
    S,
    /// South-east, 315°.
    SE,
}

impl Sector {
    /// Every sector, east first, counter-clockwise.
    pub const ALL: [Self; 8] = [
        Self::E,
        Self::NE,
        Self::N,
        Self::NW,
        Self::W,
        Self::SW,
        Self::S,
        Self::SE,
    ];

    /// Returns k: the sector's angle is 45k°.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Returns the sector at 45k°, for any k (taken modulo 8).
    #[must_use]
    pub const fn from_index(k: usize) -> Self {
        Self::ALL[k % 8]
    }

    /// Returns the sector nearest the direction of `v`, a y-down vector (rule 6).
    #[must_use]
    pub fn of(v: Vec2) -> Self {
        let degrees = (-v.y).atan2(v.x).to_degrees().rem_euclid(360.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is in 0..8"
        )]
        let k = (((degrees + 22.5).rem_euclid(360.0)) / 45.0).floor() as usize;
        Self::from_index(k)
    }

    /// Returns the unit direction of the sector on a y-down screen.
    #[must_use]
    pub fn direction(self) -> Vec2 {
        #[expect(clippy::cast_precision_loss, reason = "the index is below 8")]
        let angle = (45.0 * self.index() as f64).to_radians();
        Vec2::new(angle.cos(), -angle.sin())
    }
}

/// Where a label sits: its sector and how far it is pushed out, in pixels (rule 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Slot {
    /// The sector.
    pub sector: Sector,
    /// The push, in pixels.
    pub push_px: u8,
}

/// One placed label.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// The station named.
    pub station: StationId,
    /// The label's box `(x0, y0, x1, y1)` in pixels from the station's centre, padding included.
    /// It doesn't scale with fractional zoom: at scale s the box is at `centre · s + offset`.
    pub offset: [f64; 4],
    /// The slot it was placed in.
    pub slot: Slot,
}

/// Everything one level needs, in world pixels at the level (s = 1).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelInput {
    /// The whole zoom level.
    pub level: u8,
    /// Every station with a capsule, in any order: placement sorts by [`order_key`]. Stations
    /// that get no name still block other names with their capsules.
    pub stations: Vec<StationInput>,
    /// Every strand drawn at the level.
    pub strands: Vec<StrandInput>,
    /// Stations joined by a line, as indices into `stations`, for consistency (rule 10).
    pub edges: Vec<(usize, usize)>,
}

/// One station of a [`LevelInput`].
#[derive(Debug, Clone, PartialEq)]
pub struct StationInput {
    /// The station.
    pub id: StationId,
    /// Its display name (rule 3).
    pub name: String,
    /// The lines that serve it.
    pub lines: Vec<Line>,
    /// Its importance (rule 4).
    pub importance: u32,
    /// Its centre in world pixels at the level.
    pub centre: Vec2,
    /// One end of its capsule, in pixels from `centre`.
    pub from: Vec2,
    /// The other end of its capsule, in pixels from `centre`.
    pub to: Vec2,
    /// The capsule's unit axis (rule 6).
    pub axis: Vec2,
    /// Its label's box, or `None` if it has no name to draw.
    pub size: Option<LabelSize>,
    /// `true` if a more important station with the same name is near, so this one gets no
    /// label (rule 5).
    pub hidden_twin: bool,
}

/// One strand of a [`LevelInput`]: point i is at `base[i] · s + offset[i]` at scale s.
#[derive(Debug, Clone, PartialEq)]
pub struct StrandInput {
    /// The strand's line.
    pub line: Line,
    /// Points on the corridor's curve, in world pixels at the level.
    pub base: Vec<Vec2>,
    /// The strand's offset from each base point, in pixels; the same at every scale.
    pub offset: Vec<Vec2>,
}

/// The constants of rules 7–14. [`Default`] gives the spec's values.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelParams {
    /// Gap between the capsule's stroke and the label, in pixels (rule 7).
    pub gap: f64,
    /// Pushes tried for each sector, in order, in pixels (rule 7).
    pub push_px: [u8; 3],
    /// Cost of a sector 0, 1 or 2 steps from the capsule axis (rule 9).
    pub dir_pen: [f64; 3],
    /// Ink is measured inside the label's box grown by this, in pixels (rule 9).
    pub ink_inflate: f64,
    /// Weight of ink from lines that don't serve the station (rule 9).
    pub other_line_weight: f64,
    /// Other capsules nearer than this, in pixels, add cost (rule 9).
    pub near_px: f64,
    /// Cost per pixel a capsule is nearer than `near_px` (rule 9).
    pub near_weight: f64,
    /// Extra cost when a capsule is nearer than `gap + push + 0.5` (rule 9).
    pub crowd_penalty: f64,
    /// Cost per pixel of push (rule 9).
    pub push_weight: f64,
    /// Cost when the label's centre is nearer another capsule than its own (rule 9).
    pub ambiguous: f64,
    /// Cost of a slot other than the one used at the level above (rule 9).
    pub hold: f64,
    /// Candidates this much dearer than the cheapest may be chosen for consistency (rule 10).
    pub consistency_tolerance: f64,
    /// Sweeps of the consistency pass (rule 10).
    pub consistency_sweeps: usize,
    /// Run the one-label repair (rule 13).
    pub repair: bool,
    /// Clearance kept from other capsules, in pixels (rule 8).
    pub cap_clear: f64,
    /// The sectors tried, in order. All eight by default.
    pub sectors: Vec<Sector>,
}

impl Default for LabelParams {
    fn default() -> Self {
        Self {
            gap: 1.5,
            push_px: [0, 2, 4],
            dir_pen: [0.0, 8.0, 30.0],
            ink_inflate: 2.5,
            other_line_weight: 1.5,
            near_px: 8.0,
            near_weight: 3.0,
            crowd_penalty: 25.0,
            push_weight: 1.0,
            ambiguous: 100.0,
            hold: 6.0,
            consistency_tolerance: 4.0,
            consistency_sweeps: 3,
            repair: true,
            cap_clear: 0.5,
            sectors: Sector::ALL.to_vec(),
        }
    }
}

/// Names for every level, [`MIN_LABEL_LEVEL`] to [`MAX_LABEL_LEVEL`], placed top-down (rule 14).
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// Index 0 is level [`MIN_LABEL_LEVEL`].
    levels: Vec<Vec<Placed>>,
}

impl Placement {
    /// Places every level, the highest first: a level may only name stations the level above
    /// named, so a name never disappears when you zoom in (rule 14).
    ///
    /// Placement never reads the viewport. Compute again only when label sizes or the visible
    /// lines change.
    #[must_use]
    pub fn compute(geometry: &Geometry, sizes: &impl LabelSizes, params: &LabelParams) -> Self {
        let mut levels: Vec<Vec<Placed>> = Vec::new();
        for level in (MIN_LABEL_LEVEL..=MAX_LABEL_LEVEL).rev() {
            let input = geometry.label_level(level, sizes);
            let placed = place_level(&input, levels.last().map(Vec::as_slice), params);
            levels.push(placed);
        }
        levels.reverse();
        Self { levels }
    }

    /// Returns the labels for `zoom`: none below [`MIN_LABEL_LEVEL`], else those of the whole
    /// level `zoom_level(zoom)`, capped at [`MAX_LABEL_LEVEL`] (rule 1).
    #[must_use]
    pub fn at(&self, zoom: f64) -> &[Placed] {
        if zoom.is_nan() || zoom < f64::from(MIN_LABEL_LEVEL) {
            return &[];
        }
        self.level(zoom_level(zoom).min(MAX_LABEL_LEVEL))
    }

    /// Returns the labels of whole zoom `level`, or none if it isn't placed.
    #[must_use]
    pub fn level(&self, level: u8) -> &[Placed] {
        level
            .checked_sub(MIN_LABEL_LEVEL)
            .and_then(|i| self.levels.get(usize::from(i)))
            .map_or(&[], Vec::as_slice)
    }
}

/// Returns `id`'s importance (rule 4), counted over its whole interchange complex.
///
/// That is 10 per line stopping anywhere in the complex ([`Network::hub_of`]), +10 for an
/// interchange, +6 for a rail hub, +4 for a junction and +3 for a terminus. A station with no
/// hub counts alone. 0 for a station not in `network`.
///
/// So the Tube's Stratford counts the Elizabeth line and the Mildmay too, and every station of
/// one complex has the same importance.
#[must_use]
pub fn importance(network: &Network, id: &StationId) -> u32 {
    score(network, &network.hub_of(id))
}

/// What a complex's stations are sorted by, ascending: the one that carries the name first
/// (rule 5).
type BearerKey<'a> = (Reverse<u32>, Option<Line>, String, &'a StationId);

/// What same-name stations outside a complex are sorted by, ascending: the one that keeps the
/// name first (rule 5).
type TwinKey<'a> = (Reverse<u32>, Option<Line>, &'a StationId);

/// Importance of `stations` taken as one place (rule 4): see [`importance`].
fn score(network: &Network, stations: &[&Station]) -> u32 {
    if stations.is_empty() {
        return 0;
    }
    let lines: BTreeSet<Line> = stations
        .iter()
        .flat_map(|s| s.lines.iter().copied())
        .collect();
    let lines = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    let mut junction = false;
    let mut terminus = false;
    let mut hub = false;
    for station in stations {
        for line in Line::ALL {
            let distinct: BTreeSet<&StationId> =
                network.neighbours(line, &station.id).iter().collect();
            junction |= distinct.len() >= 3;
            terminus |= distinct.len() == 1;
        }
        hub |= RAIL_HUBS.contains(&display_name(&station.name).as_str());
    }
    10 * lines
        + if lines >= 2 { 10 } else { 0 }
        + if hub { 6 } else { 0 }
        + if junction { 4 } else { 0 }
        + if terminus { 3 } else { 0 }
}

/// The importance of `station` alone, leaving its complex out: which station of a complex
/// carries the complex's name (rule 5).
fn own_importance(network: &Network, station: &Station) -> u32 {
    score(network, &[station])
}

/// Returns the key stations are placed in, ascending: most important first, then by display
/// name, then by id (rule 4).
#[must_use]
pub fn order_key<'a>(
    importance: u32,
    name: &'a str,
    id: &'a StationId,
) -> (Reverse<u32>, &'a str, &'a StationId) {
    (Reverse(importance), name, id)
}

/// Returns the stations that get no label (rule 5): one name per interchange complex, and one
/// per same-name pair outside them.
///
/// 1. In each complex ([`Station::hub`]) only one station is named: the most important on its
///    own (the station alone, not the complex); on a tie, the one whose first line comes first
///    in [`Line`] order (so the Tube before the Elizabeth line and the Overground); then by
///    display name and id. So the Tube's Liverpool Street names its complex, and the Tube's
///    Canary Wharf (one line, like the Elizabeth line's) names its own.
/// 2. Among the rest, a station whose display name a station before it shares less than
///    `dup_m` metres away gets no name either. Stations go by importance; on a tie, by first
///    line in [`Line`] order as in step 1 (so the Central's Bethnal Green keeps its name and
///    the Weaver's, 463 m away, loses it); then by id. This is the rule for stations with no
///    hub, such as the Bakerloo's and the Circle's Edgware Road.
#[must_use]
pub fn hidden_twins(network: &Network, dup_m: f64) -> BTreeSet<StationId> {
    hidden_twins_among(network, |_| true, dup_m)
}

/// Like [`hidden_twins`], but only among the stations for which `among` is true.
///
/// A station left out neither hides a twin nor is hidden. Pass the stations that have a capsule,
/// so a twin whose lines are all hidden doesn't take the name with it (rule 15).
#[must_use]
pub fn hidden_twins_among(
    network: &Network,
    among: impl Fn(&StationId) -> bool,
    dup_m: f64,
) -> BTreeSet<StationId> {
    let candidates: Vec<&Station> = network.stations().iter().filter(|s| among(&s.id)).collect();
    let mut hidden = BTreeSet::new();
    let mut hubs: BTreeMap<&str, Vec<BearerKey>> = BTreeMap::new();
    for station in &candidates {
        if let Some(hub) = &station.hub {
            hubs.entry(hub).or_default().push((
                Reverse(own_importance(network, station)),
                station.lines.iter().copied().min(),
                display_name(&station.name),
                &station.id,
            ));
        }
    }
    for mut members in hubs.into_values() {
        members.sort();
        hidden.extend(members.iter().skip(1).map(|m| m.3.clone()));
    }

    let mut groups: HashMap<String, Vec<TwinKey>> = HashMap::new();
    for station in candidates.iter().filter(|s| !hidden.contains(&s.id)) {
        groups
            .entry(display_name(&station.name))
            .or_default()
            .push((
                Reverse(importance(network, &station.id)),
                station.lines.iter().copied().min(),
                &station.id,
            ));
    }
    for mut ids in groups.into_values() {
        if ids.len() < 2 {
            continue;
        }
        // Like a complex's bearer: the Tube wins a tie, not whichever id sorts first.
        ids.sort();
        let pos = |id: &StationId| network.station(id).map(|s| s.pos);
        for (i, &(_, _, a)) in ids.iter().enumerate() {
            let near = ids[..i].iter().any(|&(_, _, b)| {
                !hidden.contains(b)
                    && matches!((pos(a), pos(b)), (Some(pa), Some(pb)) if distance_m(pa, pb) < dup_m)
            });
            if near {
                hidden.insert(a.clone());
            }
        }
    }
    hidden
}

/// Returns the exact range of scales in `[1, s_max]` where two labels overlap with positive
/// area, or `None` if they never do (rule 11).
///
/// Label i is the box `r_i` (as an offset from its station) around centre `c_i · s`. Every
/// overlap condition is linear in s, so the set is one interval. Labels that only touch don't
/// overlap.
#[must_use]
pub fn overlap_interval(
    c1: Vec2,
    r1: [f64; 4],
    c2: Vec2,
    r2: [f64; 4],
    s_max: f64,
) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (1.0, s_max);
    for (ca, cb, axis) in [(c1.x, c2.x, 0), (c1.y, c2.y, 1)] {
        // start_a(s) < end_b(s) − EPS, then start_b(s) < end_a(s) − EPS.
        for (slope, value) in [
            (ca - cb, r1[axis] - r2[axis + 2]),
            (cb - ca, r2[axis] - r1[axis + 2]),
        ] {
            // value + slope · s < −EPS
            if slope.abs() < 1e-12 {
                if value >= -EPS {
                    return None;
                }
            } else if slope > 0.0 {
                hi = f64::min(hi, (-EPS - value) / slope);
            } else {
                lo = f64::max(lo, (-EPS - value) / slope);
            }
            if lo > hi {
                return None;
            }
        }
    }
    Some((lo, hi))
}

/// Returns `true` if the label `offset` from `centre` comes within `clear` pixels of the
/// capsule from `from` to `to` around `other`, at any scale in `[1, s_max]` (rule 8).
///
/// The capsule is tested as an oriented box round its stroke, exactly, by separating axes; the
/// box's corners make the test conservative by at most 1.55 pixels.
#[must_use]
pub fn hits_capsule(
    centre: Vec2,
    offset: [f64; 4],
    other: Vec2,
    from: Vec2,
    to: Vec2,
    clear: f64,
    s_max: f64,
) -> bool {
    CapBox::new(from, to, clear).hit(centre - other, offset, s_max)
}

/// An oriented box round a capsule's stroke, grown by the clearance (rule 8).
#[derive(Debug, Clone, Copy)]
struct CapBox {
    /// The box's centre, in pixels from the station.
    centre: Vec2,
    /// The capsule's direction, or east for a dot.
    u: Vec2,
    /// Half-size along `u`.
    half_u: f64,
    /// Half-size across `u`.
    half_v: f64,
}

impl CapBox {
    fn new(from: Vec2, to: Vec2, clear: f64) -> Self {
        let d = to - from;
        let length = d.length();
        let u = if length > 1e-9 {
            d * length.recip()
        } else {
            Vec2::new(1.0, 0.0)
        };
        Self {
            centre: (from + to) * 0.5,
            u,
            half_u: length / 2.0 + CAPSULE_RADIUS + clear,
            half_v: CAPSULE_RADIUS + clear,
        }
    }

    /// Exact test over `[1, s_max]` for a label `offset` from its station, where `delta` is
    /// the label's station centre minus this capsule's station centre at s = 1.
    fn hit(&self, delta: Vec2, offset: [f64; 4], s_max: f64) -> bool {
        let u = self.u;
        let v = Vec2::new(-u.y, u.x);
        let (rw, rh) = ((offset[2] - offset[0]) / 2.0, (offset[3] - offset[1]) / 2.0);
        let rc = rect_mid(offset);
        let (mut lo, mut hi) = (1.0, s_max);
        for m in [Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0), u, v] {
            let half_rect = m.x.abs() * rw + m.y.abs() * rh;
            let half_box = self.half_u * m.dot(u).abs() + self.half_v * m.dot(v).abs();
            let slope = m.dot(delta);
            let value = m.dot(rc - self.centre);
            match axis_interval(value, slope, half_rect + half_box, lo, hi) {
                Some((a, b)) => (lo, hi) = (a, b),
                None => return false,
            }
        }
        true
    }
}

/// The scales in `[lo, hi]` where `|value + slope · s| < half − EPS`, or `None`.
fn axis_interval(value: f64, slope: f64, half: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    let half = half - EPS;
    if half <= 0.0 {
        return None;
    }
    if slope.abs() < 1e-12 {
        return (value.abs() < half).then_some((lo, hi));
    }
    let (t1, t2) = ((-half - value) / slope, (half - value) / slope);
    let (lo, hi) = (lo.max(t1.min(t2)), hi.min(t1.max(t2)));
    (lo <= hi).then_some((lo, hi))
}

/// One candidate box for a station (rule 7) and its cost (rule 9).
#[derive(Debug, Clone, Copy)]
struct Candidate {
    cost: f64,
    slot: Slot,
    offset: [f64; 4],
}

impl Candidate {
    /// The box's centre, in pixels from the station.
    fn mid(&self) -> Vec2 {
        rect_mid(self.offset)
    }
}

/// The centre of rect `r`.
fn rect_mid(r: [f64; 4]) -> Vec2 {
    Vec2::new(f64::midpoint(r[0], r[2]), f64::midpoint(r[1], r[3]))
}

/// Returns the box for sector `sector` and `push` pixels, as an offset from the station, for a
/// capsule with ends `d0` and `d1` (rule 7).
fn candidate_offset(
    d0: Vec2,
    d1: Vec2,
    sector: Sector,
    size: LabelSize,
    gap: f64,
    push: f64,
) -> [f64; 4] {
    let (width, height) = (size.width, size.height);
    let dir = sector.direction();
    // The end furthest along `key`; d0 on a tie.
    let furthest = |key: &dyn Fn(Vec2) -> f64| if key(d1) > key(d0) { d1 } else { d0 };
    let reach = CAPSULE_RADIUS + gap;
    let middle = (d0 + d1) * 0.5;
    let (rect, shift) = match sector {
        Sector::E | Sector::W => {
            let mut end = furthest(&|e| e.x * dir.x);
            if (d0.x - d1.x).abs() < 1.0 {
                end = middle;
            }
            let x = if sector == Sector::E {
                d0.x.max(d1.x) + reach
            } else {
                d0.x.min(d1.x) - reach - width
            };
            let shift = if sector == Sector::E { push } else { -push };
            (
                [x, end.y - height / 2.0, x + width, end.y + height / 2.0],
                Vec2::new(shift, 0.0),
            )
        }
        Sector::N | Sector::S => {
            let mut end = furthest(&|e| e.y * dir.y);
            if (d0.y - d1.y).abs() < 1.0 {
                end = middle;
            }
            let y = if sector == Sector::N {
                d0.y.min(d1.y) - reach - height
            } else {
                d0.y.max(d1.y) + reach
            };
            let shift = if sector == Sector::N { -push } else { push };
            (
                [end.x - width / 2.0, y, end.x + width / 2.0, y + height],
                Vec2::new(0.0, shift),
            )
        }
        Sector::NE | Sector::NW | Sector::SW | Sector::SE => {
            let end = furthest(&|e| e.dot(dir));
            let q = reach / 2f64.sqrt();
            let sx = if dir.x > 0.0 { 1.0 } else { -1.0 };
            let sy = if dir.y > 0.0 { 1.0 } else { -1.0 };
            let (cx, cy) = (end.x + sx * q, end.y + sy * q);
            let x0 = if sx > 0.0 { cx } else { cx - width };
            let y0 = if sy > 0.0 { cy } else { cy - height };
            let shift = Vec2::new(sx * push / 2f64.sqrt(), sy * push / 2f64.sqrt());
            ([x0, y0, x0 + width, y0 + height], shift)
        }
    };
    [
        rect[0] + shift.x,
        rect[1] + shift.y,
        rect[2] + shift.x,
        rect[3] + shift.y,
    ]
}

/// Sectors between `k` and the nearer of `axis` and its opposite: 0, 1 or 2 (rule 9).
fn steps(k: Sector, axis: Sector) -> usize {
    let (k, n) = (k.index(), axis.index());
    [k + 8 - n, n + 8 - k, k + 16 - n - 4, n + 4 + 8 - k]
        .into_iter()
        .map(|d| d % 8)
        .min()
        .unwrap_or(0)
}

/// Rounds a cost to 6 decimals, so float noise doesn't decide ties.
fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// Sign of the side of the line a → b that a box centred `mid` from its station lies on: the
/// sign of cross(b − a, mid), or 0 when that is tiny (rule 10).
fn side(e: Vec2, mid: Vec2) -> i32 {
    let cross = e.x * mid.y - e.y * mid.x;
    if cross.abs() < 1e-9 * (e.x.abs() + e.y.abs() + 1.0) {
        0
    } else if cross > 0.0 {
        1
    } else {
        -1
    }
}

/// Length of segment `p`–`q` inside rect `r` (Liang–Barsky).
fn segment_in_rect(p: Vec2, q: Vec2, rect: [f64; 4]) -> f64 {
    let delta = q - p;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (pp, qq) in [
        (-delta.x, p.x - rect[0]),
        (delta.x, rect[2] - p.x),
        (-delta.y, p.y - rect[1]),
        (delta.y, rect[3] - p.y),
    ] {
        if pp == 0.0 {
            if qq < 0.0 {
                return 0.0;
            }
        } else {
            let t = qq / pp;
            if pp < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return 0.0;
            }
        }
    }
    (t1 - t0) * delta.length()
}

/// Distance from `c` to segment `p`–`q`.
fn segment_distance(point: Vec2, start: Vec2, end: Vec2) -> f64 {
    let delta = end - start;
    let length2 = delta.dot(delta);
    let t = if length2 == 0.0 {
        0.0
    } else {
        ((point - start).dot(delta) / length2).clamp(0.0, 1.0)
    };
    (point - start - delta * t).length()
}

fn point_in(p: Vec2, r: [f64; 4]) -> bool {
    r[0] <= p.x && p.x <= r[2] && r[1] <= p.y && p.y <= r[3]
}

fn point_rect_distance(p: Vec2, r: [f64; 4]) -> f64 {
    let dx = (r[0] - p.x).max(0.0).max(p.x - r[2]);
    let dy = (r[1] - p.y).max(0.0).max(p.y - r[3]);
    dx.hypot(dy)
}

/// Distance from segment `p`–`q` to rect `r`, 0 if they meet.
fn segment_rect_distance(p: Vec2, q: Vec2, r: [f64; 4]) -> f64 {
    if segment_in_rect(p, q, r) > 0.0 || point_in(p, r) || point_in(q, r) {
        return 0.0;
    }
    let corners = [
        Vec2::new(r[0], r[1]),
        Vec2::new(r[2], r[1]),
        Vec2::new(r[0], r[3]),
        Vec2::new(r[2], r[3]),
    ];
    corners
        .into_iter()
        .map(|c| segment_distance(c, p, q))
        .chain([point_rect_distance(p, r), point_rect_distance(q, r)])
        .fold(f64::INFINITY, f64::min)
}

fn inflate(r: [f64; 4], d: f64) -> [f64; 4] {
    [r[0] - d, r[1] - d, r[2] + d, r[3] + d]
}

fn translate(r: [f64; 4], by: Vec2) -> [f64; 4] {
    [r[0] + by.x, r[1] + by.y, r[2] + by.x, r[3] + by.y]
}

/// Grid cell of a coordinate.
#[expect(
    clippy::cast_possible_truncation,
    reason = "world pixels at zoom 17 are far below i64's range"
)]
fn cell(x: f64, size: f64) -> i64 {
    (x / size).floor() as i64
}

/// Which items one query has visited, without clearing a set per query.
#[derive(Debug, Default)]
struct Marks {
    round: u32,
    marks: Vec<u32>,
}

impl Marks {
    /// Starts a new query over `len` items.
    fn next_round(&mut self, len: usize) {
        if self.marks.len() < len {
            self.marks.resize(len, 0);
        }
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            self.marks.fill(0);
            self.round = 1;
        }
    }

    /// Marks item `i`; returns `false` if this query already had.
    fn mark(&mut self, i: usize) -> bool {
        match self.marks.get_mut(i) {
            Some(m) if *m == self.round => false,
            Some(m) => {
                *m = self.round;
                true
            }
            None => false,
        }
    }
}

/// Every strand segment at one scale, in a uniform grid, for measuring ink.
#[derive(Debug)]
struct InkGrid {
    scale: f64,
    /// (start, end, line), in world pixels at `scale`.
    segments: Vec<(Vec2, Vec2, Line)>,
    cells: HashMap<(i64, i64), Vec<usize>>,
}

impl InkGrid {
    fn new(strands: &[StrandInput], scale: f64) -> Self {
        let mut segments = Vec::new();
        let mut cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for strand in strands {
            let points: Vec<Vec2> = strand
                .base
                .iter()
                .zip(&strand.offset)
                .map(|(&b, &o)| b * scale + o)
                .collect();
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                let i = segments.len();
                segments.push((a, b, strand.line));
                // Only the cells the segment passes through: per column of cells, the rows
                // its piece inside that column spans. Long diagonals at zoom 17 would
                // otherwise fill their whole bounding box.
                let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
                let dx = b.x - a.x;
                let y_at = |x: f64| a.y + (b.y - a.y) * ((x - a.x) / dx);
                for gx in cell(x0, INK_CELL_PX)..=cell(x1, INK_CELL_PX) {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "cell indices are far below 2^52"
                    )]
                    let left = gx as f64 * INK_CELL_PX;
                    let (lo, hi) = (x0.max(left), x1.min(left + INK_CELL_PX));
                    let (ya, yb) = if dx == 0.0 {
                        (a.y.min(b.y), a.y.max(b.y))
                    } else {
                        (y_at(lo).min(y_at(hi)), y_at(lo).max(y_at(hi)))
                    };
                    for gy in cell(ya - 1e-6, INK_CELL_PX)..=cell(yb + 1e-6, INK_CELL_PX) {
                        cells.entry((gx, gy)).or_default().push(i);
                    }
                }
            }
        }
        Self {
            scale,
            segments,
            cells,
        }
    }

    /// Strand length inside `rect` (world pixels at this scale), weighting other lines.
    ///
    /// `seen` marks segments already counted: a segment in several cells counts once.
    fn ink(&self, rect: [f64; 4], own: &[Line], other_weight: f64, seen: &mut Marks) -> f64 {
        seen.next_round(self.segments.len());
        let mut total = 0.0;
        for gx in cell(rect[0], INK_CELL_PX)..=cell(rect[2], INK_CELL_PX) {
            for gy in cell(rect[1], INK_CELL_PX)..=cell(rect[3], INK_CELL_PX) {
                for &i in self.cells.get(&(gx, gy)).into_iter().flatten() {
                    if !seen.mark(i) {
                        continue;
                    }
                    let (a, b, line) = self.segments[i];
                    let length = segment_in_rect(a, b, rect);
                    if length > 0.0 {
                        total += length
                            * if own.contains(&line) {
                                1.0
                            } else {
                                other_weight
                            };
                    }
                }
            }
        }
        total
    }
}

/// Places the names of one level (rules 6–13).
///
/// `above` is the level above's result: only the stations it named may be named here, and a
/// slot other than the one used there costs [`LabelParams::hold`] more. `None` for the top
/// level. Returns the labels in [`order_key`] order.
#[must_use]
pub fn place_level(input: &LevelInput, above: Option<&[Placed]>, p: &LabelParams) -> Vec<Placed> {
    LevelPlacer::new(input, above, p).place()
}

/// The state of one [`place_level`] call. Stations are referred to by index into
/// `input.stations`.
struct LevelPlacer<'a> {
    input: &'a LevelInput,
    p: &'a LabelParams,
    /// The stations to name, in [`order_key`] order.
    order: Vec<usize>,
    /// Each station's slot at the level above.
    held: HashMap<&'a StationId, Slot>,
    boxes: Vec<CapBox>,
    /// Stations whose capsules may meet station i's labels, sorted by id, without i.
    near_caps: Vec<Vec<usize>>,
    /// Stations whose labels may meet station i's, sorted by id, without i.
    near_labels: Vec<Vec<usize>>,
    /// Line neighbours among the stations to name, sorted by id.
    neighbours: Vec<Vec<usize>>,
    /// Candidates per station, sorted by (cost, sector, push); empty if not named.
    candidates: Vec<Vec<Candidate>>,
    /// The candidate preferred by the consistency pass.
    preferred: Vec<usize>,
    /// The label placed per station.
    placed: Vec<Option<Candidate>>,
}

impl<'a> LevelPlacer<'a> {
    fn new(input: &'a LevelInput, above: Option<&'a [Placed]>, p: &'a LabelParams) -> Self {
        let stations = &input.stations;
        let n = stations.len();
        let allowed: Option<HashSet<&StationId>> =
            above.map(|a| a.iter().map(|l| &l.station).collect());
        let held: HashMap<&StationId, Slot> = above
            .into_iter()
            .flatten()
            .map(|l| (&l.station, l.slot))
            .collect();
        let mut order: Vec<usize> = (0..n)
            .filter(|&i| {
                let s = &stations[i];
                s.size.is_some()
                    && !s.hidden_twin
                    && allowed.as_ref().is_none_or(|a| a.contains(&s.id))
            })
            .collect();
        order.sort_by(|&a, &b| {
            let key = |s: &'a StationInput| order_key(s.importance, &s.name, &s.id);
            key(&stations[a]).cmp(&key(&stations[b]))
        });

        let boxes: Vec<CapBox> = stations
            .iter()
            .map(|s| CapBox::new(s.from, s.to, p.cap_clear))
            .collect();
        // Rule 15: how far any label or capsule can reach from its station's centre.
        let cap_ext = boxes
            .iter()
            .map(|b| b.centre.x.abs().max(b.centre.y.abs()) + b.half_u)
            .fold(0.0, f64::max);
        let (max_w, max_h) = order
            .iter()
            .filter_map(|&i| stations[i].size)
            .fold((0.0_f64, 0.0_f64), |(w, h), s| {
                (w.max(s.width), h.max(s.height))
            });
        let max_push = p.push_px.iter().copied().max().map_or(0.0, f64::from);
        let ext = max_w.max(max_h) + CAPSULE_RADIUS + p.gap + max_push + cap_ext + 2.0;
        let reach_caps = ext + cap_ext + p.near_px + 1.0;
        let reach_labels = 2.0 * ext;

        let mut by_id: Vec<usize> = (0..n).collect();
        by_id.sort_by(|&a, &b| stations[a].id.cmp(&stations[b].id));
        let within = |i: usize, reach: f64| -> Vec<usize> {
            let c = stations[i].centre;
            by_id
                .iter()
                .copied()
                .filter(|&o| {
                    let d = stations[o].centre - c;
                    o != i && d.x.abs() <= reach && d.y.abs() <= reach
                })
                .collect()
        };
        let mut near_caps = vec![Vec::new(); n];
        let mut near_labels = vec![Vec::new(); n];
        for &i in &order {
            near_caps[i] = within(i, reach_caps);
            near_labels[i] = within(i, reach_labels);
        }

        let mut named = vec![false; n];
        for &i in &order {
            named[i] = true;
        }
        let mut neighbour_sets: Vec<BTreeSet<&StationId>> = vec![BTreeSet::new(); n];
        let mut index_of: HashMap<&StationId, usize> = HashMap::new();
        for (i, s) in stations.iter().enumerate() {
            index_of.insert(&s.id, i);
        }
        for &(a, b) in &input.edges {
            if a < n && b < n && a != b && named[a] && named[b] {
                neighbour_sets[a].insert(&stations[b].id);
                neighbour_sets[b].insert(&stations[a].id);
            }
        }
        let neighbours = neighbour_sets
            .into_iter()
            .map(|set| {
                set.into_iter()
                    .filter_map(|id| index_of.get(id).copied())
                    .collect()
            })
            .collect();

        Self {
            input,
            p,
            order,
            held,
            boxes,
            near_caps,
            near_labels,
            neighbours,
            candidates: vec![Vec::new(); n],
            preferred: vec![0; n],
            placed: vec![None; n],
        }
    }

    fn place(mut self) -> Vec<Placed> {
        let grids: Vec<InkGrid> = INK_SCALES
            .iter()
            .map(|&s| InkGrid::new(&self.input.strands, s))
            .collect();
        for k in 0..self.order.len() {
            let i = self.order[k];
            self.candidates[i] = self.candidates_for(i, &grids);
        }
        self.consistency();
        self.greedy();
        if self.p.repair {
            self.repair();
        }
        self.order
            .iter()
            .filter_map(|&i| {
                self.placed[i].map(|c| Placed {
                    station: self.input.stations[i].id.clone(),
                    offset: c.offset,
                    slot: c.slot,
                })
            })
            .collect()
    }

    /// Rules 7–9: every candidate that passes the capsule test, with its cost, sorted.
    fn candidates_for(&self, i: usize, grids: &[InkGrid]) -> Vec<Candidate> {
        let p = self.p;
        let station = &self.input.stations[i];
        let Some(size) = station.size else {
            return Vec::new();
        };
        let axis = Sector::of(station.axis);
        let held = self.held.get(&station.id);
        let mut seen = Marks::default();
        let mut out = Vec::new();
        for &sector in &p.sectors {
            let direction = p.dir_pen[steps(sector, axis).min(2)];
            for &push_px in &p.push_px {
                let push = f64::from(push_px);
                let offset = candidate_offset(station.from, station.to, sector, size, p.gap, push);
                if self.near_caps[i].iter().any(|&o| {
                    self.boxes[o].hit(
                        station.centre - self.input.stations[o].centre,
                        offset,
                        S_MAX,
                    )
                }) {
                    continue;
                }
                let near = self.near_cost(i, offset, push);
                let ink = self.ink(i, offset, grids, &mut seen);
                let mut cost = direction + ink + near + p.push_weight * push;
                let slot = Slot { sector, push_px };
                if p.hold != 0.0 && held.is_some_and(|&h| h != slot) {
                    cost += p.hold;
                }
                out.push(Candidate {
                    cost: round6(cost),
                    slot,
                    offset,
                });
                if ink == 0.0 {
                    break;
                }
            }
        }
        out.sort_by(|a, b| {
            a.cost
                .total_cmp(&b.cost)
                .then(a.slot.sector.cmp(&b.slot.sector))
                .then(a.slot.push_px.cmp(&b.slot.push_px))
        });
        out
    }

    /// Rule 9: cost of other capsules near the box at s = 1, and of an ambiguous box.
    fn near_cost(&self, i: usize, offset: [f64; 4], push: f64) -> f64 {
        let params = self.p;
        let stations = &self.input.stations;
        let station = &stations[i];
        let capsule = |o: usize, s: f64| {
            let base = (stations[o].centre - station.centre) * s;
            (base + stations[o].from, base + stations[o].to)
        };
        let mut near = 0.0;
        for &o in &self.near_caps[i] {
            let (start, end) = capsule(o, 1.0);
            let distance = segment_rect_distance(start, end, offset) - CAPSULE_RADIUS;
            if distance < params.near_px {
                near += params.near_weight * (params.near_px - distance);
            }
            if distance < params.gap + push + 0.5 {
                near += params.crowd_penalty;
            }
        }
        if params.ambiguous != 0.0 {
            let mid = rect_mid(offset);
            let own = segment_distance(mid, station.from, station.to);
            let ambiguous = [1.0, S_MAX].into_iter().any(|s| {
                self.near_caps[i].iter().any(|&o| {
                    let (start, end) = capsule(o, s);
                    segment_distance(mid, start, end) < own
                })
            });
            if ambiguous {
                near += params.ambiguous;
            }
        }
        near
    }

    /// Rule 9: strand length under the grown box, averaged over [`INK_SCALES`].
    fn ink(&self, i: usize, offset: [f64; 4], grids: &[InkGrid], seen: &mut Marks) -> f64 {
        let station = &self.input.stations[i];
        let total: f64 = grids
            .iter()
            .map(|g| {
                let rect = inflate(
                    translate(offset, station.centre * g.scale),
                    self.p.ink_inflate,
                );
                g.ink(rect, &station.lines, self.p.other_line_weight, seen)
            })
            .sum();
        #[expect(clippy::cast_precision_loss, reason = "there are three scales")]
        let scales = grids.len().max(1) as f64;
        total / scales
    }

    /// Rule 10: prefer, among near-cheapest candidates, the side the line neighbours use.
    fn consistency(&mut self) {
        let stations = &self.input.stations;
        for _ in 0..self.p.consistency_sweeps {
            for k in 0..self.order.len() {
                let i = self.order[k];
                let cands = &self.candidates[i];
                let Some(cheapest) = cands.first().map(|c| c.cost) else {
                    continue;
                };
                let ok: Vec<usize> = (0..cands.len())
                    .filter(|&j| cands[j].cost <= cheapest + self.p.consistency_tolerance)
                    .collect();
                if ok.len() < 2 {
                    continue;
                }
                let a = stations[i].centre;
                let agree = |j: usize| -> i32 {
                    self.neighbours[i]
                        .iter()
                        .filter_map(|&o| {
                            let other = self.candidates[o].get(self.preferred[o])?;
                            let e = stations[o].centre - a;
                            Some(side(e, cands[j].mid()) * side(e, other.mid()))
                        })
                        .sum()
                };
                let mut best = ok[0];
                let mut best_key = (agree(best), -cands[best].cost);
                for &j in &ok[1..] {
                    let key = (agree(j), -cands[j].cost);
                    // Ties keep the earlier (lower-index) candidate.
                    if key.0 > best_key.0 || (key.0 == best_key.0 && key.1 > best_key.1) {
                        best = j;
                        best_key = key;
                    }
                }
                self.preferred[i] = best;
            }
        }
    }

    /// `true` if `offset` for station `i` meets no placed label but those in `ignore`.
    fn free(&self, i: usize, offset: [f64; 4], ignore: Option<usize>) -> bool {
        let stations = &self.input.stations;
        self.near_labels[i].iter().all(|&o| {
            Some(o) == ignore
                || self.placed[o].is_none_or(|c| {
                    overlap_interval(
                        stations[i].centre,
                        offset,
                        stations[o].centre,
                        c.offset,
                        S_MAX,
                    )
                    .is_none()
                })
        })
    }

    /// Rule 12: in order, the preferred candidate, then the rest, the first that fits.
    fn greedy(&mut self) {
        for k in 0..self.order.len() {
            let i = self.order[k];
            let cands = &self.candidates[i];
            let preferred = self.preferred[i];
            let tries =
                std::iter::once(preferred).chain((0..cands.len()).filter(|&j| j != preferred));
            let found = tries
                .filter_map(|j| cands.get(j))
                .find(|c| self.free(i, c.offset, None))
                .copied();
            self.placed[i] = found;
        }
    }

    /// Rule 13: an unnamed station may move the one label blocking a candidate.
    fn repair(&mut self) {
        let stations = &self.input.stations;
        for k in 0..self.order.len() {
            let i = self.order[k];
            if self.placed[i].is_some() {
                continue;
            }
            let c = stations[i].centre;
            'candidates: for cand in &self.candidates[i] {
                let mut blocking = self.near_labels[i].iter().copied().filter(|&o| {
                    self.placed[o].is_some_and(|l| {
                        overlap_interval(c, cand.offset, stations[o].centre, l.offset, S_MAX)
                            .is_some()
                    })
                });
                let (Some(b), None) = (blocking.next(), blocking.next()) else {
                    continue;
                };
                let Some(current) = self.placed[b] else {
                    continue;
                };
                let cb = stations[b].centre;
                for moved in &self.candidates[b] {
                    if moved.slot == current.slot
                        || overlap_interval(c, cand.offset, cb, moved.offset, S_MAX).is_some()
                    {
                        continue;
                    }
                    if self.free(b, moved.offset, Some(b)) {
                        self.placed[b] = Some(*moved);
                        self.placed[i] = Some(*cand);
                        break 'candidates;
                    }
                }
            }
        }
    }
}

impl Geometry {
    /// Returns what placing names at whole zoom `level` needs, in world pixels at the level
    /// (s = 1): every station with a capsule, every drawn strand and the visible lines' edges.
    ///
    /// Display names and importance (rules 3–4) come from the network; same-name twins (rule 5)
    /// only among stations with a capsule; label sizes from `sizes`.
    #[must_use]
    pub fn label_level(&self, level: u8, sizes: &impl LabelSizes) -> LevelInput {
        let zoom = f64::from(level);
        let network = self.network();
        let capsules = self.capsules_at(zoom);
        let hidden = hidden_twins_among(
            network,
            |id| capsules.is_some_and(|c| c.contains_key(id)),
            DUP_M,
        );
        let mut index: HashMap<&StationId, usize> = HashMap::new();
        let mut stations = Vec::new();
        for station in network.stations() {
            let Some(capsule) = capsules.and_then(|c| c.get(&station.id)) else {
                continue;
            };
            index.insert(&station.id, stations.len());
            stations.push(StationInput {
                id: station.id.clone(),
                name: display_name(&station.name),
                lines: station.lines.clone(),
                importance: importance(network, &station.id),
                centre: Vec2::from(crate::project(station.pos, zoom)),
                from: capsule.from,
                to: capsule.to,
                axis: capsule.axis,
                size: sizes.size(&station.id),
                hidden_twin: hidden.contains(&station.id),
            });
        }
        let strands = self
            .level(zoom)
            .strands()
            .map(|(_, line, vertices)| StrandInput {
                line,
                base: vertices
                    .iter()
                    .map(|v| Vec2::from(crate::project(v.pos, zoom)))
                    .collect(),
                offset: vertices.iter().map(|v| v.offset).collect(),
            })
            .collect();
        let edges = network
            .edges()
            .iter()
            .filter(|e| self.visible().contains(&e.line))
            .filter_map(|e| Some((*index.get(&e.a)?, *index.get(&e.b)?)))
            .collect();
        LevelInput {
            level,
            stations,
            strands,
            edges,
        }
    }
}
