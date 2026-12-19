//! Polls TfL for arrivals in the background and hands the results to the map.

use std::error::Error;
use std::time::Duration;

use gpui::{Context, Task};
use jiff::Timestamp;
use tube_core::{Client, Line, TflError};

use crate::map_view::MapView;

/// How often to ask TfL for arrivals. TfL caches the response for 30 s, so polling faster only
/// returns the same data; together with nothing else that's 2 requests a minute, well under
/// the anonymous limit.
const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// Identifies this app to TfL, as their API guidance asks.
const USER_AGENT: &str = "tfl-gpui/0.1 (+https://github.com/pataruco/tfl-gpui)";

/// Starts the polling loop: fetch all 11 lines' arrivals on a background thread, give the result
/// to the view, wait [`POLL_INTERVAL`], repeat. The loop ends when the view is dropped or the
/// returned task is.
pub fn spawn_poller(cx: &mut Context<MapView>) -> Task<()> {
    let client = Client::from_env(USER_AGENT);
    cx.spawn(async move |this, cx| {
        loop {
            let request = client.clone();
            // `ureq` blocks, so the request runs on GPUI's background thread pool, never on the
            // UI thread.
            let result = cx
                .background_executor()
                .spawn(async move { request.arrivals(&Line::ALL) })
                .await
                .map_err(|e| describe(&e));
            if let Err(error) = &result {
                tracing::warn!(%error, "TfL arrivals poll failed");
            }
            let updated = this.update(cx, |view, cx| {
                view.apply_live(result, Timestamp::now());
                cx.notify();
            });
            if updated.is_err() {
                break; // The view is gone.
            }
            cx.background_executor().timer(POLL_INTERVAL).await;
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
