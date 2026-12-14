//! The status bar: how fresh the data is, and the credits TfL's licence requires.

use gpui::{AnyElement, div, prelude::*};
use jiff::Timestamp;
use tube_core::{LiveState, LiveStatus};

use crate::network_layer::Theme;

/// Credits TfL's open-data terms require, word for word
/// (tfl.gov.uk/corporate/terms-and-conditions/transport-data-service).
const TFL_CREDITS: &str = "Powered by TfL Open Data · Contains OS data © Crown copyright and \
                           database rights 2016 · Geomni UK Map data © and database rights [2019]";

/// OpenStreetMap's ODbL attribution for the track curves (osm.org/copyright). It sits in its own
/// element that never truncates, so it stays visible however narrow the window.
const OSM_CREDIT: &str = "Track © OpenStreetMap contributors";

/// Time zone the status bar shows times in: TfL's, whatever the Mac is set to.
const LONDON: &str = "Europe/London";

/// Builds the status bar pinned to the bottom of the map.
pub fn status_bar(live: &LiveState, trains: usize, now: Timestamp, theme: &Theme) -> AnyElement {
    let updated = live.fetched_at().map(london_time);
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
        .flex()
        .justify_between()
        .gap_4()
        .px_2()
        .py_1()
        .text_xs()
        .bg(theme.status_background)
        .text_color(theme.status_text)
        .child(div().flex_none().child(text))
        .child(div().flex_1().min_w_0().truncate().child(TFL_CREDITS))
        .child(div().flex_none().child(OSM_CREDIT))
        .into_any_element()
}

/// Formats `at` as London wall-clock time, `HH:MM:SS`; falls back to UTC if the zone database
/// isn't available.
fn london_time(at: Timestamp) -> String {
    match at.in_tz(LONDON) {
        Ok(zoned) => zoned.strftime("%H:%M:%S").to_string(),
        Err(_) => format!("{} UTC", at.strftime("%H:%M:%S")),
    }
}
