//! Polls TfL for arrivals and line statuses in the background and hands the results to the map.

use std::error::Error;
use std::time::Duration;

use gpui::{Context, Task};
use jiff::Timestamp;
use tube_core::{Client, Line, TflError};

use crate::map_view::MapView;

/// How often to ask TfL for arrivals. TfL caches the response for 30 s, so polling faster only
/// returns the same data.
const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// How often to ask TfL for line statuses (M10). With arrivals every 30 s that's 2.5 requests a
/// minute, within the 3 the spec allows and well under the anonymous limit. Each is one request
/// for every line on the map, Tube, Elizabeth line and Overground alike (M12).
const STATUS_INTERVAL: Duration = Duration::from_secs(120);

/// Identifies this app to TfL, as their API guidance asks.
const USER_AGENT: &str = "tfl-gpui/0.1 (+https://github.com/pataruco/tfl-gpui)";

/// Starts the arrivals loop: fetch every line's arrivals in one request, give the result to the view, wait
/// [`POLL_INTERVAL`], repeat. The loop ends when the view is dropped or the returned task is.
pub fn spawn_poller(cx: &mut Context<MapView>) -> Task<()> {
    spawn_loop(
        cx,
        POLL_INTERVAL,
        "arrivals",
        |client| client.arrivals(&Line::ALL),
        MapView::apply_live,
    )
}

/// Starts the line status loop: fetch every line's status, give it to the view, wait
/// [`STATUS_INTERVAL`], repeat. The loop ends when the view is dropped or the returned task is.
pub fn spawn_status_poller(cx: &mut Context<MapView>) -> Task<()> {
    spawn_loop(
        cx,
        STATUS_INTERVAL,
        "line status",
        Client::line_status,
        MapView::apply_status,
    )
}

/// Runs `fetch` on a background thread every `interval`, starting now, and hands each result
/// (with the time it arrived) to `apply` on the view, then redraws. A failure is logged as a
/// failed `what` poll and passed on as text.
fn spawn_loop<T: Send + 'static>(
    cx: &mut Context<MapView>,
    interval: Duration,
    what: &'static str,
    fetch: fn(&Client) -> Result<T, TflError>,
    apply: fn(&mut MapView, Result<T, String>, Timestamp),
) -> Task<()> {
    let client = Client::from_env(USER_AGENT);
    cx.spawn(async move |this, cx| {
        loop {
            let request = client.clone();
            // `ureq` blocks, so the request runs on GPUI's background thread pool, never on the
            // UI thread.
            let result = cx
                .background_executor()
                .spawn(async move { fetch(&request) })
                .await
                .map_err(|e| describe(&e));
            if let Err(error) = &result {
                tracing::warn!(%error, "TfL {what} poll failed");
            }
            let updated = this.update(cx, |view, cx| {
                apply(view, result, Timestamp::now());
                cx.notify();
            });
            if updated.is_err() {
                break; // The view is gone.
            }
            cx.background_executor().timer(interval).await;
        }
    })
}

/// One-line description of a failed poll, including its cause ("request to … failed: timeout").
fn describe(error: &TflError) -> String {
    match error.source() {
        Some(cause) => format!("{error}: {cause}"),
        None => error.to_string(),
    }
}

/// Time between animation frames: ~30 fps is smooth for dots moving a few pixels a second and
/// costs half the CPU of the display's full refresh rate.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

/// Starts the animation loop: every [`FRAME_INTERVAL`], redraw if the window is visible and
/// some train is moving, or if the hover tooltip's text changed under a still pointer (M9).
/// Otherwise the loop just sleeps, so a hidden or idle map costs nothing to draw.
pub fn spawn_animator(cx: &mut Context<MapView>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            let alive = this.update(cx, |view, cx| {
                let now = Timestamp::now();
                // A frame re-checks the hover itself, so only check here when there's none.
                if view.needs_frame(now) || view.refresh_hover(now) {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break; // The view is gone.
            }
        }
    })
}
