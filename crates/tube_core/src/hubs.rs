//! Interchange complexes on the map (M12a): the thin connectors that join the capsules of
//! stations in one hub, as the TfL map joins an interchange's stations.
//!
//! Each mode keeps its own station and capsule (Paddington is four), so a connector shows which
//! capsules belong together. Which stations form a hub comes from TfL's `topMostParentId`
//! ([`crate::Station::hub`]); this module only decides which capsules to join.

use crate::{Geometry, ScreenPx, Viewport};

/// Returns the links of the shortest network joining every point in `points` (a minimum
/// spanning tree, by straight distance), as index pairs `(in the tree, joined)`.
///
/// Built with Prim's algorithm from point 0; on equal distances the lower index wins, so the
/// result is the same every time. Fewer than two points need no link.
#[must_use]
pub fn hub_links(points: &[ScreenPx]) -> Vec<(usize, usize)> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let distance =
        |a: usize, b: usize| (points[a].x - points[b].x).hypot(points[a].y - points[b].y);
    let mut in_tree = vec![false; n];
    in_tree[0] = true;
    // For each point outside the tree: its nearest point inside, and how far that is.
    let mut nearest: Vec<(usize, f64)> = (0..n).map(|i| (0, distance(0, i))).collect();
    let mut links = Vec::with_capacity(n - 1);
    for _ in 1..n {
        let Some(next) = (0..n)
            .filter(|&i| !in_tree[i])
            .min_by(|&a, &b| nearest[a].1.total_cmp(&nearest[b].1).then(a.cmp(&b)))
        else {
            break;
        };
        links.push((nearest[next].0, next));
        in_tree[next] = true;
        for i in (0..n).filter(|&i| !in_tree[i]) {
            let d = distance(next, i);
            if d < nearest[i].1 {
                nearest[i] = (next, d);
            }
        }
    }
    links
}

impl Geometry {
    /// Returns the connectors to draw at `viewport`, in window pixels: for every interchange
    /// complex where two or more stations have a capsule, the [`hub_links`] between their
    /// capsules' centres.
    ///
    /// A station whose lines are all hidden has no capsule and takes no part, so a complex
    /// with one capsule left draws no connector. Stations that share platforms are already one
    /// station ([`crate::Network::same_station`]) and need none.
    #[must_use]
    pub fn hub_connectors(&self, viewport: &Viewport) -> Vec<(ScreenPx, ScreenPx)> {
        let mut connectors = Vec::new();
        for stations in self.network().hubs().values() {
            let centres: Vec<ScreenPx> = stations
                .iter()
                .filter_map(|s| self.capsule(&s.id, viewport))
                .map(|(a, b)| ScreenPx {
                    x: f64::midpoint(a.x, b.x),
                    y: f64::midpoint(a.y, b.y),
                })
                .collect();
            connectors.extend(
                hub_links(&centres)
                    .into_iter()
                    .map(|(a, b)| (centres[a], centres[b])),
            );
        }
        connectors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> ScreenPx {
        ScreenPx { x, y }
    }

    #[test]
    fn fewer_than_two_points_need_no_link() {
        assert_eq!(hub_links(&[]), []);
        assert_eq!(hub_links(&[p(3.0, 4.0)]), []);
    }

    #[test]
    fn two_points_one_link() {
        assert_eq!(hub_links(&[p(0.0, 0.0), p(5.0, 0.0)]), [(0, 1)]);
    }

    #[test]
    fn a_row_is_joined_neighbour_to_neighbour() {
        // Listed out of order: the far end must join its neighbour, not point 0.
        let row = [p(0.0, 0.0), p(20.0, 0.0), p(10.0, 0.0)];
        assert_eq!(hub_links(&row), [(0, 2), (2, 1)]);
    }

    #[test]
    fn spanning_tree_takes_the_short_sides() {
        // A long thin triangle: the long side is left out.
        let triangle = [p(0.0, 0.0), p(10.0, 1.0), p(20.0, 0.0)];
        let links = hub_links(&triangle);
        assert_eq!(links, [(0, 1), (1, 2)]);
        // Four points: three links, and every point joined.
        let square = [p(0.0, 0.0), p(0.0, 10.0), p(10.0, 0.0), p(10.0, 10.0)];
        let links = hub_links(&square);
        assert_eq!(links.len(), 3);
        let mut seen = [false; 4];
        for (a, b) in links {
            seen[a] = true;
            seen[b] = true;
        }
        assert_eq!(seen, [true; 4]);
    }

    #[test]
    fn ties_go_to_the_lower_index() {
        // Points 1 and 2 are both 10 px from point 0.
        let points = [p(0.0, 0.0), p(10.0, 0.0), p(0.0, 10.0)];
        assert_eq!(hub_links(&points), [(0, 1), (0, 2)]);
        // The same point twice still links: a zero-length link draws under the capsules.
        assert_eq!(hub_links(&[p(1.0, 1.0), p(1.0, 1.0)]), [(0, 1)]);
    }
}
