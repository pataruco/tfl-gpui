//! The root view: the map, its viewport, and the mouse, trackpad and keyboard input that moves it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, FocusHandle, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent, Subscription, Task, Window,
    WindowAppearance, actions, canvas, div, prelude::*,
};
use jiff::Timestamp;
use tube_core::{
    Geometry, LatLon, LiveState, NameIndex, Network, Prediction, ScreenPx, Train, Viewport,
    group_trains,
};

use crate::network_layer::{self, Theme};
use crate::{live, overlay, trains_layer};

actions!(
    tube_map,
    [
        /// Zooms in one level around the middle of the map.
        ZoomIn,
        /// Zooms out one level around the middle of the map.
        ZoomOut,
        /// Fits the whole network back into the window.
        ResetView
    ]
);

/// Key context the map's bindings are scoped to.
const KEY_CONTEXT: &str = "MapView";

/// Space kept between the network and the window edges when fitting, so the outermost stations
/// (Amersham, Upminster, Morden…) aren't cut off.
const FIT_MARGIN: f64 = 24.0;

/// Zoom levels per keypress: one level doubles the scale, the step web maps use.
const KEY_ZOOM_STEP: f64 = 1.0;

/// Zoom levels per double-click, matching a keypress.
const DOUBLE_CLICK_ZOOM: f64 = 1.0;

/// Zoom levels per notch of a mouse wheel. Half a level makes a few notches feel like one
/// keypress without overshooting; most wheels report one line per notch.
const ZOOM_PER_LINE: f64 = 0.5;

/// Binds the map's keys: `=`/`+` zoom in, `-` zooms out, `0` resets (also with ⌘).
pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("=", ZoomIn, context),
        KeyBinding::new("+", ZoomIn, context),
        KeyBinding::new("shift-=", ZoomIn, context),
        KeyBinding::new("cmd-=", ZoomIn, context),
        KeyBinding::new("-", ZoomOut, context),
        KeyBinding::new("cmd--", ZoomOut, context),
        KeyBinding::new("0", ResetView, context),
        KeyBinding::new("cmd-0", ResetView, context),
    ]);
}

/// What the canvas last painted: shared between the view (which handles input) and the canvas's
/// paint closure (which is the only place that knows the map's size and position).
#[derive(Debug, Clone, Copy, Default)]
struct Camera {
    /// `None` until the first paint, or after a reset: the next paint fits the whole network.
    viewport: Option<Viewport>,
    /// Top-left of the map in window coordinates, to turn event positions into map pixels.
    origin: Point<Pixels>,
}

/// The root view: the network and live trains drawn through a pannable, zoomable viewport.
pub struct MapView {
    geometry: Rc<Geometry>,
    names: Rc<NameIndex>,
    live: LiveState,
    trains: Rc<Vec<Train>>,
    camera: Rc<Cell<Camera>>,
    /// Where the last drag event was, while the left button is held on the map.
    drag_from: Option<Point<Pixels>>,
    focus_handle: FocusHandle,
    _appearance: Subscription,
    /// The TfL polling loop; dropping it stops polling.
    _poll: Task<()>,
}

impl std::fmt::Debug for MapView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapView")
            .field("stations", &self.geometry.network().stations().len())
            .field("trains", &self.trains.len())
            .field("camera", &self.camera.get())
            .finish_non_exhaustive()
    }
}

impl MapView {
    /// Creates the view, starts polling TfL, and takes keyboard focus so the zoom keys work
    /// straight away.
    pub fn new(network: Network, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Redraw when macOS switches between light and dark mode.
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let names = NameIndex::new(&network);
        Self {
            geometry: Rc::new(Geometry::new(network)),
            names: Rc::new(names),
            live: LiveState::default(),
            trains: Rc::new(Vec::new()),
            camera: Rc::new(Cell::new(Camera::default())),
            drag_from: None,
            focus_handle,
            _appearance: appearance,
            _poll: live::spawn_poller(cx),
        }
    }

    /// Takes the result of a TfL poll made at `now` and regroups the trains.
    pub fn apply_live(&mut self, result: Result<Vec<Prediction>, String>, now: Timestamp) {
        self.live.apply(result, now);
        self.trains = Rc::new(group_trains(self.live.predictions()));
    }

    /// Applies `change` to the viewport (if the map has been painted yet) and redraws.
    fn change_viewport(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Viewport)) {
        let mut camera = self.camera.get();
        if let Some(viewport) = camera.viewport.as_mut() {
            change(viewport);
            self.camera.set(camera);
            cx.notify();
        }
    }

    /// Converts a window position (from an event) to map pixels.
    fn to_map(&self, position: Point<Pixels>) -> ScreenPx {
        let local = position - self.camera.get().origin;
        ScreenPx {
            x: f64::from(local.x),
            y: f64::from(local.y),
        }
    }

    /// The middle of the map, where key zooms are centred.
    fn middle(&self) -> ScreenPx {
        self.camera
            .get()
            .viewport
            .map_or(ScreenPx { x: 0.0, y: 0.0 }, |v| ScreenPx {
                x: v.width / 2.0,
                y: v.height / 2.0,
            })
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if event.click_count == 2 {
            let anchor = self.to_map(event.position);
            self.change_viewport(cx, |v| v.zoom_around(anchor, DOUBLE_CLICK_ZOOM));
        } else {
            self.drag_from = Some(event.position);
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag_from = None;
            return;
        }
        if let Some(from) = self.drag_from.replace(event.position) {
            let delta = event.position - from;
            self.change_viewport(cx, |v| v.pan_by(f64::from(delta.x), f64::from(delta.y)));
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag_from = None;
    }

    /// Mouse wheels (whole lines) zoom around the pointer; trackpads (pixels) pan, the way
    /// Apple Maps behaves. Pinch to zoom on a trackpad.
    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.delta {
            ScrollDelta::Lines(lines) => {
                let anchor = self.to_map(event.position);
                let zoom = f64::from(lines.y) * ZOOM_PER_LINE;
                self.change_viewport(cx, |v| v.zoom_around(anchor, zoom));
            }
            ScrollDelta::Pixels(pixels) => {
                let (dx, dy) = (f64::from(pixels.x), f64::from(pixels.y));
                self.change_viewport(cx, |v| v.pan_by(dx, dy));
            }
        }
    }

    /// A pinch's `delta` is a fraction of magnification (0.1 = 10% bigger); zoom levels are
    /// powers of two, so the change in level is `log2(1 + delta)`.
    fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.to_map(event.position);
        let zoom = (1.0 + f64::from(event.delta)).log2();
        if zoom.is_finite() {
            self.change_viewport(cx, |v| v.zoom_around(anchor, zoom));
        }
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let middle = self.middle();
        self.change_viewport(cx, |v| v.zoom_around(middle, KEY_ZOOM_STEP));
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let middle = self.middle();
        self.change_viewport(cx, |v| v.zoom_around(middle, -KEY_ZOOM_STEP));
    }

    fn reset_view(&mut self, _: &ResetView, _: &mut Window, cx: &mut Context<Self>) {
        let mut camera = self.camera.get();
        camera.viewport = None;
        self.camera.set(camera);
        cx.notify();
    }
}

impl Render for MapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme::light(),
        };
        let now = Timestamp::now();
        let geometry = Rc::clone(&self.geometry);
        let names = Rc::clone(&self.names);
        let trains = Rc::clone(&self.trains);
        let camera = Rc::clone(&self.camera);
        let status = overlay::status_bar(&self.live, self.trains.len(), now, &theme);

        div()
            .relative()
            .size_full()
            .bg(theme.background)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_view))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .on_pinch(cx.listener(Self::pinch))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        let mut state = camera.get();
                        let viewport = if let Some(mut viewport) = state.viewport {
                            // Keep centre and zoom when the window is resized.
                            viewport.width = f64::from(bounds.size.width);
                            viewport.height = f64::from(bounds.size.height);
                            viewport
                        } else {
                            let Some((sw, ne)) = geometry.network().bounds() else {
                                return;
                            };
                            fit_viewport(sw, ne, bounds)
                        };
                        state.viewport = Some(viewport);
                        state.origin = bounds.origin;
                        camera.set(state);
                        network_layer::paint(geometry.network(), &viewport, bounds, &theme, window);
                        trains_layer::paint(
                            &geometry, &names, &trains, &viewport, bounds, &theme, now, window,
                        );
                    },
                )
                .size_full(),
            )
            .child(status)
    }
}

/// Fits the network's bounding box into `bounds`, leaving [`FIT_MARGIN`] on every side.
fn fit_viewport(sw: LatLon, ne: LatLon, bounds: Bounds<Pixels>) -> Viewport {
    let width = f64::from(bounds.size.width);
    let height = f64::from(bounds.size.height);
    let mut viewport = Viewport::fit(
        sw,
        ne,
        (width - 2.0 * FIT_MARGIN).max(1.0),
        (height - 2.0 * FIT_MARGIN).max(1.0),
    );
    viewport.width = width;
    viewport.height = height;
    viewport
}
