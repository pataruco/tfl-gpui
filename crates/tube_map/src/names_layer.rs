//! Paints station names (M8) into a canvas: a box in the map's background colour, then the
//! shaped name on top (spec "Station names", rule 16).
//!
//! Where each name goes is decided once, by `tube_core::Placement`; this module only moves the
//! placed boxes with the viewport and skips those off the canvas. Nothing here shapes or places.

use std::collections::HashMap;

use gpui::{App, Bounds, ContentMask, Pixels, ShapedLine, TextAlign, Window, fill, point, px};
use tube_core::{
    FONT_PX, LINE_HEIGHT, LabelSize, Network, PAD, Placed, ScreenPx, StationId, Viewport,
};

use crate::network_layer::{Theme, to_point};

/// Opacity of the box behind each name: the lines under it fade, the name stays readable.
const BOX_OPACITY: f32 = 0.85;

/// Corner radius of the box behind each name, in pixels.
const BOX_RADIUS: f32 = 2.0;

/// Paints `labels` (the placement for `viewport.zoom`) inside `bounds`: for each, a box in the
/// map's background colour, then its shaped name. Labels off the canvas are skipped and those at
/// its edge are clipped. A label whose station has no shaped name draws nothing.
#[expect(
    clippy::too_many_arguments,
    reason = "a paint pass needs the data, the view, the colours and GPUI's window and app"
)]
pub fn paint(
    network: &Network,
    labels: &[Placed],
    shaped: &HashMap<StationId, ShapedLine>,
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    if labels.is_empty() {
        return;
    }
    let centre = |id: &StationId| network.station(id).map(|s| viewport.to_screen(s.pos));
    let visible = visible_labels(labels, centre, viewport.width, viewport.height);
    let background = theme.background.opacity(BOX_OPACITY);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the padding and line height are a few pixels, exact in f32"
    )]
    let (pad, line_height) = (px(PAD as f32), px((FONT_PX * LINE_HEIGHT) as f32));
    let origin = bounds.origin;
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for (label, [x0, y0, x1, y1]) in visible {
            let Some(line) = shaped.get(&label.station) else {
                continue;
            };
            let rect = Bounds::from_corners(
                to_point(origin, ScreenPx { x: x0, y: y0 }),
                to_point(origin, ScreenPx { x: x1, y: y1 }),
            );
            window.paint_quad(fill(rect, background).corner_radii(px(BOX_RADIUS)));
            let text_origin = rect.origin + point(pad, pad);
            if let Err(error) =
                line.paint(text_origin, line_height, TextAlign::Left, None, window, cx)
            {
                tracing::debug!(%error, station = label.station.as_str(), "painting a name failed");
            }
        }
    });
}

/// A label's box on the canvas, `(x0, y0, x1, y1)` in map pixels: its station's centre on screen
/// plus the placed offset. The offset never scales with zoom (rule 0).
#[must_use]
pub(crate) fn label_rect(centre: ScreenPx, offset: [f64; 4]) -> [f64; 4] {
    let [x0, y0, x1, y1] = offset;
    [centre.x + x0, centre.y + y0, centre.x + x1, centre.y + y1]
}

/// Whether any part of `rect` lies on a canvas `width` × `height` pixels. A label at the edge is
/// clipped, not moved; one that only touches the edge has nothing to draw.
#[must_use]
pub(crate) fn on_canvas(rect: [f64; 4], width: f64, height: f64) -> bool {
    let [x0, y0, x1, y1] = rect;
    x1 > 0.0 && x0 < width && y1 > 0.0 && y0 < height
}

/// The labels to draw and their boxes on the canvas, in `labels`' order. A label is skipped if
/// `centre` doesn't know its station or if its box is off the canvas.
#[must_use]
pub(crate) fn visible_labels(
    labels: &[Placed],
    centre: impl Fn(&StationId) -> Option<ScreenPx>,
    width: f64,
    height: f64,
) -> Vec<(&Placed, [f64; 4])> {
    labels
        .iter()
        .filter_map(|label| {
            let rect = label_rect(centre(&label.station)?, label.offset);
            on_canvas(rect, width, height).then_some((label, rect))
        })
        .collect()
}

/// A name's box from its shaped width in pixels (rule 2): the text plus padding, one line high.
#[must_use]
pub(crate) fn label_size(text_width: f32) -> LabelSize {
    LabelSize::for_text(f64::from(text_width), FONT_PX)
}

#[cfg(test)]
mod tests {
    use tube_core::{Sector, Slot};

    use super::*;

    fn placed(id: &str, offset: [f64; 4]) -> Placed {
        Placed {
            station: StationId::new(id),
            offset,
            slot: Slot {
                sector: Sector::E,
                push_px: 0,
            },
        }
    }

    const fn at(x: f64, y: f64) -> ScreenPx {
        ScreenPx { x, y }
    }

    #[test]
    fn rect_is_centre_plus_offset() {
        let rect = label_rect(at(100.0, 50.0), [4.75, -8.875, 64.75, 8.875]);
        assert_eq!(rect, [104.75, 41.125, 164.75, 58.875]);
    }

    #[test]
    fn inside_and_edge_labels_are_drawn() {
        assert!(on_canvas([10.0, 10.0, 70.0, 27.75], 800.0, 600.0));
        // Across the left and bottom edges: clipped, still drawn.
        assert!(on_canvas([-30.0, 10.0, 30.0, 27.75], 800.0, 600.0));
        assert!(on_canvas([10.0, 590.0, 70.0, 607.75], 800.0, 600.0));
    }

    #[test]
    fn labels_off_the_canvas_are_culled() {
        let (w, h) = (800.0, 600.0);
        assert!(!on_canvas([-70.0, 10.0, -10.0, 27.75], w, h), "left");
        assert!(!on_canvas([810.0, 10.0, 870.0, 27.75], w, h), "right");
        assert!(!on_canvas([10.0, -30.0, 70.0, -12.25], w, h), "above");
        assert!(!on_canvas([10.0, 610.0, 70.0, 627.75], w, h), "below");
        // Only touching an edge: nothing to draw.
        assert!(!on_canvas([-60.0, 10.0, 0.0, 27.75], w, h), "touching left");
        assert!(
            !on_canvas([10.0, 600.0, 70.0, 617.75], w, h),
            "touching bottom"
        );
    }

    #[test]
    fn visible_labels_keep_order_and_skip_unknown_or_off_canvas() {
        let labels = [
            placed("A", [4.75, -8.875, 64.75, 8.875]),
            placed("GONE", [4.75, -8.875, 64.75, 8.875]),
            placed("FAR", [4.75, -8.875, 64.75, 8.875]),
            placed("B", [-64.75, -8.875, -4.75, 8.875]),
        ];
        let centre = |id: &StationId| match id.as_str() {
            "A" => Some(at(100.0, 100.0)),
            "FAR" => Some(at(5000.0, 100.0)),
            "B" => Some(at(30.0, 300.0)),
            _ => None,
        };
        let shown = visible_labels(&labels, centre, 800.0, 600.0);
        let ids: Vec<&str> = shown.iter().map(|(p, _)| p.station.as_str()).collect();
        assert_eq!(ids, ["A", "B"]);
        assert_eq!(shown[0].1, [104.75, 91.125, 164.75, 108.875]);
        // B's box runs off the left edge: clipped, not moved.
        assert_eq!(shown[1].1, [-34.75, 291.125, 25.25, 308.875]);
    }

    #[test]
    fn size_adds_padding_and_one_line() {
        let size = label_size(30.0);
        assert!((size.width - 34.0).abs() < 1e-9, "{size:?}");
        assert!((size.height - 17.75).abs() < 1e-9, "{size:?}");
    }
}
