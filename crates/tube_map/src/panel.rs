//! The line panel (M10): one row per line with its colour, live status and a show/hide box,
//! under a small header per mode: Underground, Elizabeth line, Overground (M12a).
//!
//! It sits to the right of the map and is built in `MapView::render`, so it follows light and
//! dark mode. Eighteen rows are cheap to build every frame, so it needs no view or list of its
//! own; the rows scroll when the window is short.

use std::collections::BTreeSet;

use gpui::{
    AnyElement, ClickEvent, FontWeight, MouseButton, MouseMoveEvent, SharedString, Window, div,
    prelude::*, px,
};
use jiff::Timestamp;
use tube_core::{Line, Mode, StatusState, badness};

use crate::map_view::MapView;
use crate::network_layer::Theme;
use crate::overlay::{london_time, swatch};

/// Width of the panel in logical pixels: room for "Hammersmith & City" and a short status.
pub const PANEL_W: f32 = 240.0;

/// Opacity of a hidden line's row.
const HIDDEN_OPACITY: f32 = 0.45;

/// Side of a row's show/hide box.
const CHECKBOX: f32 = 12.0;

/// Width of the tooltip with a line's disruption reasons; long reasons wrap.
const REASON_TIP_W: f32 = 280.0;

/// Builds the panel: a header with how fresh the statuses are, then a row per line under a
/// header per mode, in line order. `wanted` are the lines the user wants shown; clicking a row
/// toggles its line.
pub fn line_panel(
    wanted: &BTreeSet<Line>,
    status: &StatusState,
    now: Timestamp,
    theme: &Theme,
    cx: &mut Context<MapView>,
) -> AnyElement {
    let header = div()
        .flex()
        .flex_none()
        .items_baseline()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child("Lines"))
        .child(
            div()
                .text_xs()
                .text_color(theme.panel_muted)
                .child(freshness(status, now)),
        );
    let mut rows = Vec::with_capacity(Mode::ALL.len() + Line::ALL.len());
    for mode in Mode::ALL {
        rows.push(mode_header(mode, theme));
        for line in mode.lines() {
            // `Line::ALL` order, so a row keeps its id whatever the headers.
            let ix = line_index(line);
            rows.push(row(ix, line, wanted.contains(&line), status, theme, cx));
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(PANEL_W))
        .h_full()
        .border_l_1()
        .border_color(theme.panel_border)
        .bg(theme.panel_background)
        .text_sm()
        .text_color(theme.panel_text)
        // The map's own handlers don't see the pointer here: hide its tooltip, and forget where
        // any drag got to so one that comes back onto the map doesn't jump. A press made here
        // never pans the map, even if it is dragged onto it.
        .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            view.leave_map(event.pressed_button == Some(MouseButton::Left), cx);
        }))
        .child(header)
        .child(
            div()
                .id("line-panel")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
}

/// The small header above a mode's rows, such as "Overground".
fn mode_header(mode: Mode, theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .px_3()
        .pt_2()
        .pb_0p5()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.panel_muted)
        .child(mode.name())
        .into_any_element()
}

/// `line`'s place in [`Line::ALL`]: its row's id.
fn line_index(line: Line) -> usize {
    Line::ALL.iter().position(|&l| l == line).unwrap_or(0)
}

/// The header text: when the statuses arrived, or why there are none.
fn freshness(status: &StatusState, now: Timestamp) -> String {
    match (status.fetched_at(), status.last_error()) {
        (Some(at), _) if status.is_stale(now) => format!("Stale · {}", london_time(at, "%H:%M")),
        (Some(at), _) => format!("Status {}", london_time(at, "%H:%M")),
        (None, Some(_)) => "Status unavailable".to_owned(),
        (None, None) => "Checking status…".to_owned(),
    }
}

/// One line's row: swatch, name, status and show/hide box. Hovering shows TfL's reasons, if
/// there are any.
fn row(
    ix: usize,
    line: Line,
    shown: bool,
    status: &StatusState,
    theme: &Theme,
    cx: &mut Context<MapView>,
) -> AnyElement {
    let state = status.line(line);
    let good = state.is_none_or(|s| badness(s.severity) == 0);
    let reasons = state
        .map(|s| s.reasons.join("\n\n"))
        .filter(|r| !r.is_empty());
    let checkbox = div()
        .flex_none()
        .size(px(CHECKBOX))
        .rounded_sm()
        .border_1()
        .border_color(theme.panel_muted)
        .when(shown, |d| d.bg(theme.panel_text));
    let row = div()
        .id(("line", ix))
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .cursor_pointer()
        .hover(|s| s.bg(theme.row_hover))
        .active(|s| s.bg(theme.row_pressed))
        .when(!shown, |d| d.opacity(HIDDEN_OPACITY))
        .child(swatch(line, theme.panel_border))
        .child(div().flex_none().child(line.name()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_right()
                .when(good, |d| d.text_color(theme.panel_muted))
                .when(!good, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(status.describe(line).to_owned()),
        )
        .child(checkbox)
        .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| view.toggle_line(line, cx)));
    match reasons {
        Some(text) => {
            let (text, theme) = (SharedString::from(text), *theme);
            row.tooltip(move |_, cx| {
                cx.new(|_| ReasonTip {
                    text: text.clone(),
                    theme,
                })
                .into()
            })
            .into_any_element()
        }
        None => row.into_any_element(),
    }
}

/// A tooltip with a line's disruption reasons, wrapped to a fixed width.
struct ReasonTip {
    text: SharedString,
    theme: Theme,
}

impl Render for ReasonTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(REASON_TIP_W))
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(self.theme.tooltip_border)
            .bg(self.theme.tooltip_background)
            .shadow_md()
            .text_xs()
            .text_color(self.theme.tooltip_text)
            .child(self.text.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_their_line_order_ids() {
        let ids: Vec<usize> = Mode::ALL
            .into_iter()
            .flat_map(Mode::lines)
            .map(line_index)
            .collect();
        assert_eq!(ids, (0..Line::ALL.len()).collect::<Vec<_>>());
        // M12b: the DLR takes 11, after the Tube lines; the Elizabeth line moved from 11 to 12.
        assert_eq!(line_index(Line::Dlr), 11);
        assert_eq!(line_index(Line::Elizabeth), 12);
    }

    #[test]
    fn dlr_has_a_header_of_its_own() {
        let headers: Vec<&str> = Mode::ALL.into_iter().map(Mode::name).collect();
        assert_eq!(
            headers,
            ["Underground", "DLR", "Elizabeth line", "Overground"]
        );
        assert_eq!(Mode::Dlr.lines().collect::<Vec<_>>(), [Line::Dlr]);
    }
}
