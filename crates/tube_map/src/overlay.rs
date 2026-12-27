//! Things drawn over the map: the status bar (how fresh the data is, and the credits TfL's
//! licence requires), the hover tooltip (M9) and the card about the followed train (M13).

use gpui::{
    Anchor, AnyElement, Bounds, ClickEvent, Div, FontWeight, Hsla, MouseButton, MouseMoveEvent,
    Pixels, Point, Stateful, anchored, deferred, div, point, prelude::*, px, rgb,
};
use jiff::Timestamp;
use tube_core::{Line, LiveState, LiveStatus, ScreenPx};

use crate::hover::{FollowCard, NextStop, Tooltip};
use crate::map_view::MapView;
use crate::network_layer::Theme;

/// Credits TfL's open-data terms require, word for word
/// (tfl.gov.uk/corporate/terms-and-conditions/transport-data-service).
const TFL_CREDITS: &str = "Powered by TfL Open Data · Contains OS data © Crown copyright and \
                           database rights 2016 · Geomni UK Map data © and database rights [2019]";

/// OpenStreetMap's ODbL attribution for the track curves alone, when the street map is off. It
/// sits in its own element that never truncates, so it stays visible however narrow the window.
const OSM_TRACK_CREDIT: &str = "Track © OpenStreetMap contributors";

/// OpenStreetMap's attribution while the street map shows: it covers the tiles and the track.
const OSM_CREDIT: &str = "© OpenStreetMap contributors";

/// Where the OSM credit leads when clicked: the licence and attribution page OSM asks for.
const OSM_COPYRIGHT_URL: &str = "https://www.openstreetmap.org/copyright";

/// Time zone the status bar shows times in: TfL's, whatever the Mac is set to.
const LONDON: &str = "Europe/London";

/// Height of the status bar in logical pixels: one line of extra-small text with a little room
/// above and below. Fixed, so [`crate::hover`] knows which part of the map the bar covers.
pub const STATUS_BAR_HEIGHT: f32 = 28.0;

/// Space between the follow card and the map's top and left edges.
const CARD_MARGIN: f32 = 8.0;

/// Width of the follow card (M13): room for "Next: Hammersmith · 12 min"; longer text is cut
/// short. Width and height are fixed, so [`over_follow_card`] knows what the card covers.
const CARD_W: f32 = 260.0;

/// Height of the follow card: three lines of extra-small text (19 px each), the gaps between
/// them, and the padding and border around them.
const CARD_H: f32 = 72.0;

/// Side of the follow card's close button.
const CARD_CLOSE: f32 = 18.0;

/// Builds the status bar pinned to the bottom of the map: data freshness, the "Map" switch for
/// the street tiles (`tiles_on` is its state), and the credits. The OSM credit opens OSM's
/// copyright page.
pub fn status_bar(
    live: &LiveState,
    trains: usize,
    now: Timestamp,
    tiles_on: bool,
    theme: &Theme,
    cx: &mut Context<MapView>,
) -> AnyElement {
    let updated = live.fetched_at().map(|at| london_time(at, "%H:%M:%S"));
    let text = match (live.status(now), updated) {
        (LiveStatus::Fresh, Some(at)) => format!("Updated {at} · {trains} trains"),
        (LiveStatus::Stale, Some(at)) => match live.last_error() {
            Some(error) => format!("Stale — last update {at} ({error})"),
            None => format!("Stale — last update {at}"),
        },
        (status, _) => status.to_string(),
    };
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(STATUS_BAR_HEIGHT))
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_2()
        .text_xs()
        .bg(theme.status_background)
        .text_color(theme.status_text)
        .child(div().flex_none().child(text))
        .child(
            link("map-toggle")
                .child(if tiles_on { "Map: on" } else { "Map: off" })
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| view.toggle_tiles(cx))),
        )
        .child(div().flex_1().min_w_0().truncate().child(TFL_CREDITS))
        .child(
            link("osm-credit")
                .child(if tiles_on {
                    OSM_CREDIT
                } else {
                    OSM_TRACK_CREDIT
                })
                .on_click(|_, _, cx| cx.open_url(OSM_COPYRIGHT_URL)),
        )
        .into_any_element()
}

/// A clickable piece of the status bar that never truncates. A press on it stops there, so it
/// doesn't also start a drag on the map or count towards a double-click zoom.
fn link(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .hover(Styled::underline)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Formats `at` as London wall-clock time with `strftime` `format`, such as `"%H:%M:%S"`; falls
/// back to UTC if the zone database isn't available.
pub fn london_time(at: Timestamp, format: &str) -> String {
    match at.in_tz(LONDON) {
        Ok(zoned) => zoned.strftime(format).to_string(),
        Err(_) => format!("{} UTC", at.strftime(format)),
    }
}

/// The box around the pointer a tooltip is placed beside, as offsets from the pointer: it covers
/// the macOS arrow (about 12 by 19 px below and right of its tip), so the tooltip never hides
/// what it describes.
const CURSOR_BOX: (f32, f32, f32, f32) = (-4.0, -4.0, 16.0, 22.0);

/// Side of a line's colour swatch in a tooltip.
const SWATCH: f32 = 10.0;

/// Width of a hollow swatch's coloured edge: of [`SWATCH`]'s 10 px, 3 each side leave a 4 px
/// middle, about the share a hollow line leaves (M12a).
const HOLLOW_EDGE: f32 = 3.0;

/// Builds the tooltip for `tooltip` beside the pointer at `cursor` (window coordinates).
///
/// It sits below and to the right of the pointer. `anchored` moves it to the other side of the
/// pointer when it would cross a window edge, and then snaps it inside the window, so it never
/// clips. `deferred` draws it above everything else.
pub fn tooltip(tooltip: &Tooltip, cursor: Point<Pixels>, theme: &Theme) -> AnyElement {
    let (left, top, right, bottom) = CURSOR_BOX;
    let target = Bounds::from_corners(
        cursor + point(px(left), px(top)),
        cursor + point(px(right), px(bottom)),
    );
    let body = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.tooltip_border)
        .bg(theme.tooltip_background)
        .shadow_md()
        .text_xs()
        .text_color(theme.tooltip_text)
        .whitespace_nowrap();
    let body = match tooltip {
        Tooltip::Train {
            line,
            destination,
            next,
        } => body
            .child(
                line_row(*line, theme)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(line.full_name()),
            )
            .children(destination.as_ref().map(|d| div().child(format!("To {d}"))))
            .children(next.as_ref().map(|n| div().child(format!("Next: {n}")))),
        Tooltip::Station { name, lines } => body
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
            .children(
                lines
                    .iter()
                    .map(|&line| line_row(line, theme).child(line.name())),
            ),
    };
    deferred(
        anchored()
            .attach(target, Anchor::BottomRight)
            .anchor(Anchor::TopLeft)
            .child(body),
    )
    .into_any_element()
}

/// Builds the card about the followed train (M13), at the top left of the map, with a button to
/// stop following. Presses on it never reach the map, but the second of a double-click that began
/// on the map before the card showed still zooms it ([`MapView::press_card`]).
pub fn follow_card(card: &FollowCard, theme: &Theme, cx: &mut Context<MapView>) -> AnyElement {
    let next = match &card.next {
        NextStop::Known(next) => Some(format!("Next: {next}")),
        NextStop::Unknown => None,
        NextStop::Waiting => Some("Waiting for an update".to_owned()),
    };
    let close = div()
        .id("stop-following")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(CARD_CLOSE))
        .rounded_sm()
        .cursor_pointer()
        .hover(|s| s.bg(theme.row_hover))
        .active(|s| s.bg(theme.row_pressed))
        .child("×")
        .on_click(cx.listener(|view, _: &ClickEvent, _, cx| view.close_card(cx)));
    div()
        .absolute()
        .top(px(CARD_MARGIN))
        .left(px(CARD_MARGIN))
        .w(px(CARD_W))
        .h(px(CARD_H))
        .flex()
        .flex_col()
        .gap_0p5()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.tooltip_border)
        .bg(theme.tooltip_background)
        .shadow_md()
        .text_xs()
        .text_color(theme.tooltip_text)
        // The map behind sees no mouse input here, so it has to be told that the pointer left
        // it, as over the line panel.
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, event, _, cx| view.press_card(event, cx)),
        )
        .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            view.leave_map(event.pressed_button == Some(MouseButton::Left), cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    line_row(card.line, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(card.line.full_name()),
                )
                .child(close),
        )
        .children(
            card.destination
                .as_ref()
                .map(|d| div().truncate().child(format!("To {d}"))),
        )
        .children(next.map(|n| div().truncate().child(n)))
        .into_any_element()
}

/// Whether `p` (map pixels) is on the follow card, when it shows.
pub fn over_follow_card(p: ScreenPx) -> bool {
    let within = |at: f64, length: f32| {
        let start = f64::from(CARD_MARGIN);
        (start..start + f64::from(length)).contains(&at)
    };
    within(p.x, CARD_W) && within(p.y, CARD_H)
}

/// A row that starts with `line`'s colour swatch; the caller adds the text.
fn line_row(line: Line, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(swatch(line, theme.tooltip_border))
}

/// `line`'s colour swatch: filled and outlined in `border`, or for a hollow line (the
/// Overground), a square ring of its colour around whatever lies behind, as the line is drawn.
pub fn swatch(line: Line, border: Hsla) -> gpui::Div {
    let square = div().flex_none().size(px(SWATCH)).rounded_sm();
    if line.is_hollow() {
        square
            .border(px(HOLLOW_EDGE))
            .border_color(rgb(line.colour()))
    } else {
        square
            .border_1()
            .border_color(border)
            .bg(rgb(line.colour()))
    }
}
