//! The root view: the map, its viewport, and the mouse, trackpad and keyboard input that moves it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, Bounds, Entity, FocusHandle, KeyBinding, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, StyleRefinement, Subscription, Task, Window, actions, canvas, div, prelude::*,
};
use jiff::Timestamp;
use tube_core::{
    Geometry, LatLon, LiveState, Motion, NameIndex, Network, Prediction, ScreenPx, Train, Viewport,
    group_trains, match_trains, place,
};

use crate::hover::Hover;
use crate::names_view::NamesView;
use crate::network_layer::Theme;
use crate::network_view::NetworkView;
use crate::trains_layer::TrainSpots;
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

/// How long a train is assumed to stand at each station. Tube dwell times are typically 20–30
/// seconds; it only shapes the glide, since arrival times come from TfL.
const DWELL_S: f64 = 20.0;

/// A train and how it moves until the next poll; `motion` is `None` if it couldn't be placed.
#[derive(Debug, Clone)]
pub struct MovingTrain {
    /// The train, from the latest poll.
    pub train: Train,
    /// Its planned movement.
    pub motion: Option<Motion>,
}

/// What the canvas last painted: shared between the view (which handles input) and the canvas's
/// paint closure (which is the only place that knows the map's size and position).
#[derive(Debug, Clone, Copy, Default)]
pub struct Camera {
    /// `None` until the first paint, or after a reset: the next paint fits the whole network.
    viewport: Option<Viewport>,
    /// Top-left of the map in window coordinates, to turn event positions into map pixels.
    origin: Point<Pixels>,
}

/// The root view: the network and live trains drawn through a pannable, zoomable viewport.
pub struct MapView {
    geometry: Arc<Geometry>,
    names: Rc<NameIndex>,
    live: LiveState,
    trains: Rc<Vec<MovingTrain>>,
    /// Where `trains` were on screen in the last frame rendered: painted, and hit-tested by
    /// `hover` until the next frame.
    spots: Rc<TrainSpots>,
    /// The pointer and its tooltip (M9).
    hover: Hover,
    /// Whether any part of the window is on screen; animation pauses when it isn't.
    visible: bool,
    camera: Rc<Cell<Camera>>,
    /// Where the last drag event was, while the left button is held on the map.
    drag_from: Option<Point<Pixels>>,
    /// Lines and stations, drawn once and reused until the view changes.
    network_view: Entity<NetworkView>,
    /// Station names, above the trains: drawn once per view change, never per animation frame.
    names_view: Entity<NamesView>,
    focus_handle: FocusHandle,
    _appearance: Subscription,
    /// The TfL polling loop; dropping it stops polling.
    _poll: Task<()>,
    /// The redraw loop that animates trains.
    _animate: Task<()>,
    _visibility: Subscription,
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
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            view.visible = visibility.is_visible();
            cx.notify();
        });
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let names = NameIndex::new(&network);
        let geometry = Arc::new(Geometry::new(network));
        let camera = Rc::new(Cell::new(Camera::default()));
        let network_view = {
            let (geometry, camera) = (Arc::clone(&geometry), Rc::clone(&camera));
            cx.new(|cx| NetworkView::new(geometry, camera, window, cx))
        };
        let names_view = {
            let (geometry, camera) = (Arc::clone(&geometry), Rc::clone(&camera));
            cx.new(|cx| NamesView::new(geometry, camera, window, cx))
        };
        Self {
            geometry,
            names: Rc::new(names),
            live: LiveState::default(),
            trains: Rc::new(Vec::new()),
            spots: Rc::default(),
            hover: Hover::default(),
            visible: window.visibility().is_visible(),
            camera,
            network_view,
            names_view,
            drag_from: None,
            focus_handle,
            _appearance: appearance,
            _poll: live::spawn_poller(cx),
            _animate: live::spawn_animator(cx),
            _visibility: visibility,
        }
    }

    /// Takes the result of a TfL poll made at `now` and regroups the trains.
    ///
    /// A failed poll only records the error: trains keep moving on their last plan.
    pub fn apply_live(&mut self, result: Result<Vec<Prediction>, String>, now: Timestamp) {
        let fresh = result.is_ok();
        self.live.apply(result, now);
        if !fresh {
            return;
        }
        let network = self.geometry.network();
        let new: Vec<Train> = group_trains(self.live.predictions());
        let old: Vec<Train> = self.trains.iter().map(|m| m.train.clone()).collect();
        let mut previous: Vec<Option<&Motion>> = vec![None; new.len()];
        for (o, n) in match_trains(&old, &new) {
            previous[n] = self.trains[o].motion.as_ref();
        }
        let moving: Vec<MovingTrain> = new
            .into_iter()
            .zip(previous)
            .map(|(train, previous)| {
                let planned = place(&train, network, &self.names, now)
                    .map(|start| Motion::new(start, now, &train, network, DWELL_S));
                // A train seen before continues from where it was drawn, never jumping back.
                let motion = match (previous, planned) {
                    (Some(previous), Some(planned)) => Some(previous.reconcile(planned, now)),
                    (_, planned) => planned,
                };
                MovingTrain { train, motion }
            })
            .collect();
        self.trains = Rc::new(moving);
        // The old spots index the old trains; the render this poll triggers computes new ones.
        self.spots = Rc::default();
    }

    /// Whether animating is worth a frame: the window is visible and some train is moving.
    pub fn needs_frame(&self, now: Timestamp) -> bool {
        self.visible
            && self.trains.iter().any(|m| {
                m.motion
                    .as_ref()
                    .is_some_and(|motion| motion.is_moving(now))
            })
    }

    /// Checks the hover again at `now` with the trains where they were last drawn, on an
    /// animation tick that draws no frame. Returns `true` if the tooltip changed (a countdown
    /// ticked over, say), so the view needs to redraw.
    pub fn refresh_hover(&mut self, now: Timestamp) -> bool {
        self.visible && self.hover.cursor().is_some() && self.update_hover(now)
    }

    /// Checks again what the pointer is over. Returns `true` if the tooltip changed.
    fn update_hover(&mut self, now: Timestamp) -> bool {
        let origin = self.camera.get().origin;
        self.hover
            .refresh(&self.geometry, &self.trains, &self.spots, origin, now)
    }

    /// Moves the pointer to `cursor` (`None` hides the tooltip) and redraws if the tooltip
    /// changed, or if it's showing and has to follow the pointer.
    fn move_hover(&mut self, cursor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let moved = cursor != self.hover.cursor();
        self.hover.set_cursor(cursor);
        let changed = self.update_hover(Timestamp::now());
        if changed || (moved && self.hover.tooltip().is_some()) {
            cx.notify();
        }
    }

    /// Records where a drag got to (`None`: the left button is up). While it's down no tooltip
    /// shows, however the pointer or the map moves. Call [`Self::move_hover`] after.
    fn set_drag(&mut self, from: Option<Point<Pixels>>) {
        self.drag_from = from;
        self.hover.set_pressed(from.is_some());
    }

    /// Applies `change` to the viewport (if the map has been painted yet) and redraws.
    fn change_viewport(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Viewport)) {
        let mut camera = self.camera.get();
        if let Some(viewport) = camera.viewport.as_mut() {
            change(viewport);
            self.camera.set(camera);
            self.redraw_network(cx);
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
        // A press may start a drag: no tooltip until the button is up again.
        self.set_drag(Some(event.position));
        self.move_hover(Some(event.position), cx);
        if event.click_count == 2 {
            let anchor = self.to_map(event.position);
            self.change_viewport(cx, |v| v.zoom_around(anchor, DOUBLE_CLICK_ZOOM));
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.set_drag(None);
            self.move_hover(Some(event.position), cx);
            return;
        }
        let from = self.drag_from;
        self.set_drag(Some(event.position));
        self.move_hover(Some(event.position), cx);
        if let Some(from) = from {
            let delta = event.position - from;
            self.change_viewport(cx, |v| v.pan_by(f64::from(delta.x), f64::from(delta.y)));
        }
    }

    /// The button may come up outside the window after a drag; `Hover` shows nothing there.
    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.set_drag(None);
        self.move_hover(Some(event.position), cx);
    }

    /// The pointer left the window: hide the tooltip.
    fn mouse_exit(&mut self, _: &MouseExitEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.set_drag(None);
        self.move_hover(None, cx);
    }

    /// Mouse wheels (whole lines) zoom around the pointer; trackpads (pixels) pan, the way
    /// Apple Maps behaves. Pinch to zoom on a trackpad.
    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The frame this redraws checks the hover again under the moved map.
        self.hover.set_cursor(Some(event.position));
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
        self.hover.set_cursor(Some(event.position));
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
        self.redraw_network(cx);
    }

    /// The viewport changed: the cached lines, stations and names must be drawn again, and so
    /// must the trains between them.
    fn redraw_network(&self, cx: &mut Context<Self>) {
        self.network_view.update(cx, |_, cx| cx.notify());
        self.names_view.update(cx, |_, cx| cx.notify());
        cx.notify();
    }
}

impl Render for MapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let now = Timestamp::now();
        // Where every train is this frame, worked out once: painted below and hit-tested here.
        // The map fills the window, so its bounds are the window's.
        let window_bounds = Bounds::new(Point::default(), window.viewport_size());
        self.spots = Rc::new(
            resolve_viewport(&self.camera, self.geometry.network(), window_bounds)
                .map_or_else(TrainSpots::default, |viewport| {
                    TrainSpots::compute(&self.geometry, &self.trains, viewport, now)
                }),
        );
        self.update_hover(now);
        let tooltip = self
            .hover
            .tooltip()
            .zip(self.hover.cursor())
            .map(|(tooltip, cursor)| overlay::tooltip(tooltip, cursor, &theme));

        let geometry = Arc::clone(&self.geometry);
        let trains = Rc::clone(&self.trains);
        let spots = Rc::clone(&self.spots);
        let camera = Rc::clone(&self.camera);
        let mouse_exit = cx.listener(Self::mouse_exit);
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
                div().absolute().size_full().child(
                    AnyView::from(self.network_view.clone())
                        .cached(StyleRefinement::default().size_full()),
                ),
            )
            .child(
                // Trains: the only layer redrawn every animation frame.
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        // Not the div's `on_mouse_exit`: that one is skipped when the last input
                        // was a key press, which would leave the tooltip up.
                        window.on_mouse_event(move |event: &MouseExitEvent, phase, window, cx| {
                            if phase.bubble() {
                                mouse_exit(event, window, cx);
                            }
                        });
                        let Some(viewport) = resolve_viewport(&camera, geometry.network(), bounds)
                        else {
                            return;
                        };
                        // Normally the spots from `render` match; if the canvas isn't where
                        // `render` assumed, work them out again rather than draw them wrong.
                        if spots.viewport == Some(viewport) {
                            trains_layer::paint(&trains, &spots, bounds, &theme, window);
                        } else {
                            let spots = TrainSpots::compute(&geometry, &trains, viewport, now);
                            trains_layer::paint(&trains, &spots, bounds, &theme, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                // Names go above trains, but in a cached view: not repainted per frame.
                div().absolute().size_full().child(
                    AnyView::from(self.names_view.clone())
                        .cached(StyleRefinement::default().size_full()),
                ),
            )
            .child(status)
            .children(tooltip)
    }
}

/// Returns the viewport for a map drawn in `bounds`, and records it (and where the map is) in
/// `camera` so input handlers can use it. Before the first paint, or after a reset, it fits the
/// whole network; afterwards it keeps centre and zoom and just adopts the new size.
///
/// The network, train and name layers all call this with the same bounds, so they always agree.
/// `MapView::render` calls it first with the window's bounds, which are the same because the map
/// fills the window, to place and hit-test the trains before they're painted.
pub fn resolve_viewport(
    camera: &Cell<Camera>,
    network: &Network,
    bounds: Bounds<Pixels>,
) -> Option<Viewport> {
    let mut state = camera.get();
    let viewport = if let Some(mut viewport) = state.viewport {
        viewport.width = f64::from(bounds.size.width);
        viewport.height = f64::from(bounds.size.height);
        viewport
    } else {
        let (sw, ne) = network.bounds()?;
        fit_viewport(sw, ne, bounds)
    };
    state.viewport = Some(viewport);
    state.origin = bounds.origin;
    camera.set(state);
    Some(viewport)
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
