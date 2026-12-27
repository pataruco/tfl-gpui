//! The root view: the map, its viewport, and the mouse, trackpad and keyboard input that moves it.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyView, App, Bounds, Entity, FocusHandle, KeyBinding, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, StyleRefinement, Subscription, Task, Window, actions, canvas, div, prelude::*, px,
};
use jiff::Timestamp;
use tube_core::{
    Chase, Follow, Geometry, LatLon, Line, LineStatusEntry, LiveState, Motion, NameIndex, Network,
    Prediction, ScreenPx, StatusState, Train, Viewport, group_trains, match_trains, place,
};

use crate::hover::{self, FollowCard, Hover, Under};
use crate::names_view::NamesView;
use crate::network_layer::Theme;
use crate::network_view::NetworkView;
use crate::panel::{self, PANEL_W};
use crate::tile_layer::TileView;
use crate::trains_layer::TrainSpots;
use crate::{live, overlay, trains_layer};

actions!(
    tube_map,
    [
        /// Zooms in one level around the middle of the map.
        ZoomIn,
        /// Zooms out one level around the middle of the map.
        ZoomOut,
        /// Fits the whole network back into the map.
        ResetView,
        /// Shows or hides the line panel.
        TogglePanel,
        /// Shows or hides the street map under the lines.
        ToggleMap,
        /// Closes what's open over the map: stops following a train.
        Dismiss
    ]
);

/// Key context the map's bindings are scoped to.
const KEY_CONTEXT: &str = "MapView";

/// Space kept between the network and the map's edges when fitting, so the outermost stations
/// (Amersham, Upminster, Morden…) aren't cut off.
const FIT_MARGIN: f64 = 24.0;

/// Whether the street map shows when the app starts (M11); the choice isn't remembered. The
/// tile view, the network view's hollow-line fill and `MapView::tiles_on` all start from it.
const TILES_AT_START: bool = true;

/// Zoom levels per keypress: one level doubles the scale, the step web maps use.
const KEY_ZOOM_STEP: f64 = 1.0;

/// Zoom levels per double-click, matching a keypress.
const DOUBLE_CLICK_ZOOM: f64 = 1.0;

/// Zoom levels per notch of a mouse wheel. Half a level makes a few notches feel like one
/// keypress without overshooting; most wheels report one line per notch.
const ZOOM_PER_LINE: f64 = 0.5;

/// How far the pointer may move, in pixels, while a press still counts as a click (M13): a
/// hand's wobble on a mouse or trackpad. Any further and the press drags the map.
const CLICK_SLOP_PX: f64 = 4.0;

/// Binds the map's keys: `=`/`+` zoom in, `-` zooms out, `0` resets (also with ⌘), `l` shows or
/// hides the line panel, `m` shows or hides the street map, Esc stops following a train.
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
        KeyBinding::new("l", TogglePanel, context),
        KeyBinding::new("m", ToggleMap, context),
        KeyBinding::new("escape", Dismiss, context),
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

impl Camera {
    /// The viewport last resolved, or `None` before the first paint and after a reset.
    pub fn viewport(&self) -> Option<Viewport> {
        self.viewport
    }
}

/// The followed train and the map's movement after it (M13).
#[derive(Debug, Clone)]
struct Following {
    follow: Follow,
    chase: Chase,
}

/// The root view: the network and live trains drawn through a pannable, zoomable viewport.
pub struct MapView {
    /// The network and its strands for the lines actually shown: `wanted_lines` once the last
    /// rebuild is done.
    geometry: Arc<Geometry>,
    /// The lines the user wants shown (M10). The panel draws these; trains, names and hover
    /// follow `geometry.visible()`, which catches up when a background rebuild finishes.
    wanted_lines: BTreeSet<Line>,
    /// Counts geometry rebuilds, so only the newest one is applied.
    rebuild_generation: u64,
    /// Each line's status from TfL (M10).
    status: StatusState,
    /// Whether the line panel is showing.
    panel_open: bool,
    /// Whether the street map shows under the lines (M11). On at start; not remembered.
    tiles_on: bool,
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
    /// The left button, and whether a press on the map is dragging it.
    drag: Drag,
    /// The latest press on the map or the follow card.
    press: Press,
    /// The train being followed, if any (M13).
    following: Option<Following>,
    /// The follow card in the last frame rendered, to tell when its countdown ticks over.
    card: Option<FollowCard>,
    /// OpenStreetMap street tiles under the lines, drawn once per view change or tile arrival.
    tile_view: Entity<TileView>,
    /// Lines and stations, drawn once and reused until the view changes.
    network_view: Entity<NetworkView>,
    /// Station names, above the trains: drawn once per view change, never per animation frame.
    names_view: Entity<NamesView>,
    focus_handle: FocusHandle,
    _appearance: Subscription,
    /// The TfL arrivals loop; dropping it stops polling.
    _poll: Task<()>,
    /// The TfL line status loop; dropping it stops polling.
    _status_poll: Task<()>,
    /// The geometry rebuild in progress after a line was toggled; dropping it cancels it.
    rebuild: Task<()>,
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
        let tile_view = {
            let (geometry, camera) = (Arc::clone(&geometry), Rc::clone(&camera));
            cx.new(|cx| TileView::new(geometry, camera, TILES_AT_START, window, cx))
        };
        let network_view = {
            let (geometry, camera) = (Arc::clone(&geometry), Rc::clone(&camera));
            cx.new(|cx| NetworkView::new(geometry, camera, TILES_AT_START, window, cx))
        };
        let names_view = {
            let (geometry, camera) = (Arc::clone(&geometry), Rc::clone(&camera));
            cx.new(|cx| NamesView::new(geometry, camera, window, cx))
        };
        let wanted_lines = geometry.visible().clone();
        Self {
            geometry,
            wanted_lines,
            rebuild_generation: 0,
            status: StatusState::default(),
            panel_open: true,
            tiles_on: TILES_AT_START,
            names: Rc::new(names),
            live: LiveState::default(),
            trains: Rc::new(Vec::new()),
            spots: Rc::default(),
            hover: Hover::default(),
            visible: window.visibility().is_visible(),
            camera,
            tile_view,
            network_view,
            names_view,
            drag: Drag::default(),
            press: Press::default(),
            following: None,
            card: None,
            focus_handle,
            _appearance: appearance,
            _poll: live::spawn_poller(cx),
            _status_poll: live::spawn_status_poller(cx),
            rebuild: Task::ready(()),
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
        let new: Vec<Train> = group_trains(self.live.predictions(), network);
        let old: Vec<Train> = self.trains.iter().map(|m| m.train.clone()).collect();
        let pairs = match_trains(&old, &new);
        let given_up = self
            .following
            .as_mut()
            .is_some_and(|f| !f.follow.poll(&new, &pairs));
        let mut previous: Vec<Option<&Motion>> = vec![None; new.len()];
        for (o, n) in pairs {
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
        if given_up {
            self.following = None;
        }
        self.drop_hidden_follow();
    }

    /// Takes the result of a TfL line status poll made at `now`. A failed poll keeps the last
    /// good statuses.
    pub fn apply_status(&mut self, result: Result<Vec<LineStatusEntry>, String>, now: Timestamp) {
        self.status.apply(result, now);
    }

    /// One animation step at `now`: moves the map after the followed train, and redraws if that
    /// moved it, a train is moving, or a countdown ticked over.
    pub fn tick(&mut self, now: Timestamp, cx: &mut Context<Self>) {
        // A moved map redraws everything, and a frame re-checks the hover and the card itself,
        // so each check is only needed when the ones before it found nothing.
        if !self.chase_train(now, cx)
            && (self.needs_frame(now) || self.refresh_hover(now) || self.card_changed(now))
        {
            cx.notify();
        }
    }

    /// Moves the map to keep the followed train in the middle (M13). Returns `true` if it moved.
    ///
    /// This runs between frames, never in `render`: it notifies the cached layers, and GPUI
    /// doesn't schedule a redraw for a notify made while it draws.
    fn chase_train(&mut self, now: Timestamp, cx: &mut Context<Self>) -> bool {
        // Nothing to go after while the train is missing or can't be placed; nothing to see
        // while the window is hidden. Either way the map eases to the train afterwards.
        let at = self.followed_point(now).filter(|_| self.visible);
        let middle = self.middle();
        let Some(following) = self.following.as_mut() else {
            return false;
        };
        let Some(at) = at else {
            following.chase.hold();
            return false;
        };
        let offset = ScreenPx {
            x: at.x - middle.x,
            y: at.y - middle.y,
        };
        let Some((dx, dy)) = following.chase.step(offset, now) else {
            return false;
        };
        self.change_viewport(cx, |v| v.pan_by(dx, dy));
        true
    }

    /// Where the followed train is on the map at `now`, in map pixels; `None` if there is none,
    /// it's missing from the latest data, or it can't be placed.
    fn followed_point(&self, now: Timestamp) -> Option<ScreenPx> {
        let viewport = self.camera.get().viewport?;
        let moving = self.trains.get(self.followed_index()?)?;
        let position = moving.motion.as_ref()?.position_at(now);
        self.geometry.position(&position, &viewport)
    }

    /// The followed train's index in `trains`, unless it's missing from the latest data.
    fn followed_index(&self) -> Option<usize> {
        self.following.as_ref()?.follow.index()
    }

    /// Follows the train at `index` in `trains`, in place of any other. The train already
    /// followed just stays followed.
    fn follow_train(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.followed_index() == Some(index) {
            return;
        }
        let Some(moving) = self.trains.get(index) else {
            return;
        };
        self.following = Some(Following {
            follow: Follow::new(index, moving.train.clone()),
            chase: Chase::default(),
        });
        // A train is drawn for a moment after its line is hidden in the panel.
        self.drop_hidden_follow();
        cx.notify();
    }

    /// Stops following and leaves the map where it is.
    pub fn stop_following(&mut self, cx: &mut Context<Self>) {
        if self.following.take().is_some() {
            cx.notify();
        }
    }

    /// Stops following a train whose line the user has hidden.
    fn drop_hidden_follow(&mut self) {
        let wanted = &self.wanted_lines;
        self.following.take_if(|f| is_hidden(&f.follow, wanted));
    }

    /// What the follow card says at `now`; `None` when no train is followed.
    fn card_at(&self, now: Timestamp) -> Option<FollowCard> {
        let follow = &self.following.as_ref()?.follow;
        let waiting = follow.index().is_none();
        Some(hover::follow_card(
            &self.geometry,
            follow.train(),
            waiting,
            now,
        ))
    }

    /// Whether the follow card would say something else at `now` than when it was drawn.
    fn card_changed(&self, now: Timestamp) -> bool {
        self.visible && self.card != self.card_at(now)
    }

    /// Whether animating is worth a frame: the window is visible and some shown train is moving.
    pub fn needs_frame(&self, now: Timestamp) -> bool {
        self.visible && any_moving(self.geometry.visible(), &self.trains, now)
    }

    /// Shows `line` if it's hidden, hides it if it's shown (M10).
    ///
    /// The panel shows the change at once. The strands are rebuilt for the new set of lines on
    /// a background thread (tens of milliseconds in a debug build), then swapped in everywhere
    /// by [`Self::use_geometry`]. A rebuild that a newer toggle overtook is thrown away.
    pub fn toggle_line(&mut self, line: Line, cx: &mut Context<Self>) {
        if !self.wanted_lines.remove(&line) {
            self.wanted_lines.insert(line);
        }
        self.drop_hidden_follow();
        self.rebuild_generation += 1;
        let generation = self.rebuild_generation;
        let wanted = self.wanted_lines.clone();
        let geometry = Arc::clone(&self.geometry);
        self.rebuild = cx.spawn(async move |this, cx| {
            let rebuilt = cx
                .background_executor()
                .spawn(async move {
                    // `set_visible` rebuilds everything that depends on the lines shown, so
                    // which lines the copy started with doesn't matter.
                    let mut geometry = Geometry::clone(&geometry);
                    geometry.set_visible(&wanted);
                    Arc::new(geometry)
                })
                .await;
            // An error only means the view is gone, and then there's nothing to update.
            let _ = this.update(cx, |view, cx| view.use_geometry(generation, rebuilt, cx));
        });
        cx.notify();
    }

    /// Swaps in `geometry`, rebuilt by toggle number `generation`, unless a newer toggle has
    /// happened since. The network and names views get the same `Arc`, and the hover forgets
    /// its station capsules.
    fn use_geometry(&mut self, generation: u64, geometry: Arc<Geometry>, cx: &mut Context<Self>) {
        if generation != self.rebuild_generation {
            return;
        }
        self.geometry = Arc::clone(&geometry);
        self.network_view.update(cx, |view, cx| {
            view.set_geometry(Arc::clone(&geometry), cx);
        });
        self.names_view
            .update(cx, |view, cx| view.set_geometry(geometry, cx));
        self.hover.invalidate();
        cx.notify();
    }

    /// The pointer is over the panel, where the map's handlers don't see it, with the left
    /// button `held` or not: hide the tooltip, and forget where a drag got to so one that comes
    /// back onto the map doesn't jump.
    pub fn leave_map(&mut self, held: bool, cx: &mut Context<Self>) {
        self.drag.leave(held);
        self.hover.set_pressed(self.drag.held);
        self.move_hover(None, cx);
    }

    /// The left button went down on the follow card. That's still the map's double-click if the
    /// first press followed a train there and so put the card under the pointer.
    pub fn press_card(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.press.down_on_card(event.click_count) {
            self.double_click(event.position, cx);
        }
    }

    /// The follow card's close button was clicked: stops following, unless the click belongs to
    /// a double-click on the train that was under the button before the card showed.
    pub fn close_card(&mut self, cx: &mut Context<Self>) {
        if !self.press.is_on_map() {
            self.stop_following(cx);
        }
    }

    /// Width the line panel takes from the window: the one place the map's width comes from.
    fn panel_width(&self) -> Pixels {
        if self.panel_open {
            px(PANEL_W)
        } else {
            Pixels::ZERO
        }
    }

    /// Where the map is in the window: all of it but the panel on the right.
    fn map_bounds(&self, window: &Window) -> Bounds<Pixels> {
        let mut size = window.viewport_size();
        size.width = (size.width - self.panel_width()).max(Pixels::ZERO);
        Bounds::new(Point::default(), size)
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
            .set_followed(self.followed_index(), self.following.is_some());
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

    /// Where a zoom at `pointer` (map pixels; `None` for a key) is centred: see [`zoom_anchor`].
    fn zoom_anchor(&self, pointer: Option<ScreenPx>) -> ScreenPx {
        let train = self.followed_point(Timestamp::now());
        zoom_anchor(self.following.is_some(), train, pointer, self.middle())
    }

    /// The middle of the map.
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
        self.drag.press(event.position);
        self.hover.set_pressed(true);
        self.move_hover(Some(event.position), cx);
        let double = self.press.down(event.click_count);
        if event.first_mouse {
            self.press.raise_window();
        }
        if double {
            self.double_click(event.position, cx);
        }
    }

    /// The second press of a double-click landed at `position` (window coordinates): zooms in.
    fn double_click(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        // The first press only brought the window to the front, so its click is still to be done.
        if self.press.raised_window {
            self.click(position, cx);
        }
        let anchor = self.zoom_anchor(Some(self.to_map(position)));
        self.change_viewport(cx, |v| v.zoom_around(anchor, DOUBLE_CLICK_ZOOM));
    }

    /// Pans while a press that started on the map is held and has moved past the click slop,
    /// which also stops following a train. A press that started on the panel doesn't pan, but no
    /// tooltip shows until its button is up.
    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let held = event.pressed_button == Some(MouseButton::Left);
        let pan = self.drag.move_to(event.position, held);
        self.hover.set_pressed(self.drag.held);
        self.move_hover(Some(event.position), cx);
        if let Some(delta) = pan {
            self.stop_following(cx);
            self.change_viewport(cx, |v| v.pan_by(f64::from(delta.x), f64::from(delta.y)));
        }
    }

    /// The button came up on the map: a press that hasn't dragged it is a click.
    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_click(event.position) && self.press.is_first() {
            self.click(event.position, cx);
        }
        self.end_press(event.position, cx);
    }

    /// The button came up off the map (over the panel or the follow card, or outside the window
    /// after a drag), so it's no click; `Hover` shows nothing there.
    fn mouse_up_out(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.end_press(event.position, cx);
    }

    fn end_press(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.drag.release();
        self.hover.set_pressed(false);
        self.move_hover(Some(position), cx);
    }

    /// The map was clicked at `position` (window coordinates): follow the train there, or stop
    /// following on empty map (M13).
    fn click(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let camera = self.camera.get();
        // A poll or a map move since the last frame leaves the spots out of date.
        if let Some(viewport) = camera.viewport
            && self.spots.viewport != Some(viewport)
        {
            let now = Timestamp::now();
            self.spots = Rc::new(TrainSpots::compute(
                &self.geometry,
                &self.trains,
                viewport,
                now,
            ));
        }
        let under = self
            .hover
            .under(&self.geometry, &self.spots, camera.origin, position);
        match click_effect(under) {
            ClickEffect::Follow(index) => self.follow_train(index, cx),
            ClickEffect::StopFollowing => self.stop_following(cx),
            ClickEffect::Nothing => {}
        }
    }

    /// The pointer left the window: hide the tooltip. A drag that comes back resumes.
    fn mouse_exit(&mut self, event: &MouseExitEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag
            .leave(event.pressed_button == Some(MouseButton::Left));
        self.hover.set_pressed(self.drag.held);
        self.move_hover(None, cx);
    }

    /// Mouse wheels (whole lines) zoom around the pointer; trackpads (pixels) pan, the way
    /// Apple Maps behaves. Pinch to zoom on a trackpad. Panning stops following a train.
    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The frame this redraws checks the hover again under the moved map.
        self.hover.set_cursor(Some(event.position));
        match scroll_move(event.delta) {
            Some(ScrollMove::Zoom(levels)) => {
                let anchor = self.zoom_anchor(Some(self.to_map(event.position)));
                self.change_viewport(cx, |v| v.zoom_around(anchor, levels));
            }
            Some(ScrollMove::Pan(dx, dy)) => {
                self.stop_following(cx);
                self.change_viewport(cx, |v| v.pan_by(dx, dy));
            }
            None => {}
        }
    }

    /// A pinch's `delta` is a fraction of magnification (0.1 = 10% bigger); zoom levels are
    /// powers of two, so the change in level is `log2(1 + delta)`.
    fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.hover.set_cursor(Some(event.position));
        let anchor = self.zoom_anchor(Some(self.to_map(event.position)));
        let zoom = (1.0 + f64::from(event.delta)).log2();
        if zoom.is_finite() {
            self.change_viewport(cx, |v| v.zoom_around(anchor, zoom));
        }
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.zoom_anchor(None);
        self.change_viewport(cx, |v| v.zoom_around(anchor, KEY_ZOOM_STEP));
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.zoom_anchor(None);
        self.change_viewport(cx, |v| v.zoom_around(anchor, -KEY_ZOOM_STEP));
    }

    /// Esc: stops following a train. With nothing to close, the key is passed on.
    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        if self.following.is_some() {
            self.stop_following(cx);
        } else {
            cx.propagate();
        }
    }

    fn toggle_panel(&mut self, _: &TogglePanel, _: &mut Window, cx: &mut Context<Self>) {
        self.panel_open = !self.panel_open;
        // The map changes width; the cached views redraw for their new size by themselves.
        cx.notify();
    }

    fn toggle_map(&mut self, _: &ToggleMap, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tiles(cx);
    }

    /// Shows the street map if it's hidden, hides it if it's shown (M11): the `m` key and the
    /// status bar's "Map" switch.
    pub fn toggle_tiles(&mut self, cx: &mut Context<Self>) {
        self.tiles_on = !self.tiles_on;
        let on = self.tiles_on;
        self.tile_view
            .update(cx, |view, cx| view.set_enabled(on, cx));
        // The hollow lines' middle changes with the tiles under it.
        self.network_view
            .update(cx, |view, cx| view.set_tiles(on, cx));
        cx.notify();
    }

    fn reset_view(&mut self, _: &ResetView, _: &mut Window, cx: &mut Context<Self>) {
        self.stop_following(cx);
        let mut camera = self.camera.get();
        camera.viewport = None;
        self.camera.set(camera);
        self.redraw_network(cx);
    }

    /// Works out what this frame shows at `now`: where the trains are, what the pointer is over
    /// and what the follow card says.
    fn prepare_frame(&mut self, window: &Window, now: Timestamp) {
        // Where every train is this frame, worked out once: painted below and hit-tested here.
        // The layers get the same bounds when they paint: the window less the panel.
        let map_bounds = self.map_bounds(window);
        self.spots = Rc::new(
            resolve_viewport(&self.camera, self.geometry.network(), map_bounds)
                .map_or_else(TrainSpots::default, |viewport| {
                    TrainSpots::compute(&self.geometry, &self.trains, viewport, now)
                }),
        );
        self.update_hover(now);
        self.card = self.card_at(now);
    }

    /// The viewport changed: the cached tiles, lines, stations and names must be drawn again, and
    /// so must the trains between them.
    fn redraw_network(&self, cx: &mut Context<Self>) {
        self.tile_view.update(cx, |_, cx| cx.notify());
        self.network_view.update(cx, |_, cx| cx.notify());
        self.names_view.update(cx, |_, cx| cx.notify());
        cx.notify();
    }
}

impl Render for MapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let now = Timestamp::now();
        self.prepare_frame(window, now);
        let tooltip = self
            .hover
            .tooltip()
            .zip(self.hover.cursor())
            .map(|(tooltip, cursor)| overlay::tooltip(tooltip, cursor, &theme));

        let card = self
            .card
            .as_ref()
            .map(|card| overlay::follow_card(card, &theme, cx));
        let followed = self.followed_index();

        let geometry = Arc::clone(&self.geometry);
        let trains = Rc::clone(&self.trains);
        let spots = Rc::clone(&self.spots);
        let camera = Rc::clone(&self.camera);
        let mouse_exit = cx.listener(Self::mouse_exit);
        let shown = shown_trains(self.geometry.visible(), &self.trains).count();
        let status = overlay::status_bar(&self.live, shown, now, self.tiles_on, &theme, cx);
        let panel = self
            .panel_open
            .then(|| panel::line_panel(&self.wanted_lines, &self.status, now, &theme, cx));

        let map = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(self.hover.over_train(), Styled::cursor_pointer)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up_out))
            .on_scroll(cx.listener(Self::scroll))
            .on_pinch(cx.listener(Self::pinch))
            .child(
                // Street tiles at the bottom (M11), cached like the network above them.
                div().absolute().size_full().child(
                    AnyView::from(self.tile_view.clone())
                        .cached(StyleRefinement::default().size_full()),
                ),
            )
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
                            trains_layer::paint(&trains, &spots, followed, bounds, &theme, window);
                        } else {
                            let spots = TrainSpots::compute(&geometry, &trains, viewport, now);
                            trains_layer::paint(&trains, &spots, followed, bounds, &theme, window);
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
            .children(card)
            .children(tooltip);

        // The panel is the map's sibling, outside its hitbox: the map's handlers never see
        // events over it. Focus and keys sit on the root, so they work over both.
        div()
            .flex()
            .size_full()
            .bg(theme.background)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_view))
            .on_action(cx.listener(Self::toggle_panel))
            .on_action(cx.listener(Self::toggle_map))
            .on_action(cx.listener(Self::dismiss))
            .child(map)
            .children(panel)
    }
}

/// What a click on the map does (M13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickEffect {
    /// Follows the train at this index of the train list.
    Follow(usize),
    /// Stops following, if a train is followed.
    StopFollowing,
    /// Leaves everything as it is.
    Nothing,
}

/// What a click does, given what's under it (`None`: the status bar, say).
fn click_effect(under: Option<Under>) -> ClickEffect {
    match under {
        Some(Under::Train(index)) => ClickEffect::Follow(index),
        Some(Under::Empty) => ClickEffect::StopFollowing,
        // A station's arrivals board comes in M14.
        Some(Under::Station(_)) | None => ClickEffect::Nothing,
    }
}

/// Where a zoom is centred. While `following` that's on the `train`, or on `middle` if where it
/// is isn't known; otherwise on the `pointer`, or on `middle` for a key.
fn zoom_anchor(
    following: bool,
    train: Option<ScreenPx>,
    pointer: Option<ScreenPx>,
    middle: ScreenPx,
) -> ScreenPx {
    let wanted = if following { train } else { pointer };
    wanted.unwrap_or(middle)
}

/// Whether the followed train is on a line that isn't in `wanted`, the lines the user wants
/// shown.
fn is_hidden(follow: &Follow, wanted: &BTreeSet<Line>) -> bool {
    !wanted.contains(&follow.train().line)
}

/// What a scroll does to the map.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScrollMove {
    /// Zooms by this many levels.
    Zoom(f64),
    /// Moves the map by this many pixels right and down.
    Pan(f64, f64),
}

/// What a scroll by `delta` does: a mouse wheel (whole lines) zooms, a trackpad (pixels) pans.
///
/// `None` for a scroll by nothing. macOS sends those when fingers touch or leave the trackpad,
/// and they must not stop following a train.
fn scroll_move(delta: ScrollDelta) -> Option<ScrollMove> {
    match delta {
        ScrollDelta::Lines(lines) => {
            (lines.y != 0.0).then(|| ScrollMove::Zoom(f64::from(lines.y) * ZOOM_PER_LINE))
        }
        ScrollDelta::Pixels(by) => {
            (by != Point::default()).then(|| ScrollMove::Pan(f64::from(by.x), f64::from(by.y)))
        }
    }
}

/// How many presses in a row the map has had at one spot, to tell clicks from double-clicks.
///
/// Only the first press of a run can be a click. By the second, a train clicked first is
/// already on its way to the middle, so what lies under the pointer is no longer what the user
/// double-clicked. A first press that only brought the window to the front is no click either.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Press {
    /// macOS's count for the latest press; 0 if the run didn't start on the map.
    count: usize,
    /// Whether the run's first press was the one that brought the window to the front.
    raised_window: bool,
}

impl Press {
    /// The left button went down on the map for the `count`th time in a row. Returns `true` if
    /// that makes a double-click.
    fn down(&mut self, count: usize) -> bool {
        if count == 1 {
            self.raised_window = false;
        }
        // A run that started elsewhere (the follow card, closed by its first click) isn't ours.
        self.count = if count == 1 || self.count > 0 {
            count
        } else {
            0
        };
        self.count == 2
    }

    /// The left button went down on the follow card for the `count`th time in a row. Returns
    /// `true` if that makes a double-click on the map: its first press landed on the map.
    fn down_on_card(&mut self, count: usize) -> bool {
        if count == 1 {
            // The card's own run. If it closes the card, the run goes on over the map, and must
            // not zoom it.
            *self = Self::default();
            return false;
        }
        self.down(count)
    }

    /// The press that just went down also brought the window to the front.
    fn raise_window(&mut self) {
        self.raised_window = true;
    }

    /// Whether the latest press belongs to a run that started on the map.
    fn is_on_map(self) -> bool {
        self.count > 0
    }

    /// Whether the latest press can be a click.
    fn is_first(self) -> bool {
        self.count == 1 && !self.raised_window
    }
}

/// The left button, as the map sees it. Only a press that lands on the map pans it: one that
/// starts on the panel and is dragged onto the map doesn't. Until the pointer has moved more
/// than [`CLICK_SLOP_PX`] from the press, it may still be a click and the map stays put (M13).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Drag {
    /// Whether the left button is held, wherever it was pressed. No tooltip shows while it is.
    held: bool,
    /// Whether the press that holds it landed on the map.
    on_map: bool,
    /// Whether that press can no longer be a click: it moved past the slop or left the map.
    moved: bool,
    /// Where the map was last panned to during that press: the press itself until the slop is
    /// passed, then the last move over the map.
    from: Option<Point<Pixels>>,
}

impl Drag {
    /// The left button went down on the map at `at`.
    fn press(&mut self, at: Point<Pixels>) {
        *self = Self {
            held: true,
            on_map: true,
            moved: false,
            from: Some(at),
        };
    }

    /// Whether letting go at `at`, on the map, makes the press a click.
    fn is_click(&self, at: Point<Pixels>) -> bool {
        self.on_map && !self.moved && self.from.is_some_and(|from| within_slop(from, at))
    }

    /// The left button came up.
    fn release(&mut self) {
        *self = Self::default();
    }

    /// The pointer left the map with the left button `held` or not. A drag keeps going if it
    /// comes back, but from where it comes back, so the map doesn't jump.
    fn leave(&mut self, held: bool) {
        if held {
            self.held = true;
            self.moved = true;
            self.from = None;
        } else {
            self.release();
        }
    }

    /// The pointer moved over the map to `at` with the left button `held` or not. Returns how
    /// far to pan the map, if a press on the map is dragging it. The move that passes the slop
    /// pans by the whole way from the press, so the map stays under the pointer.
    fn move_to(&mut self, at: Point<Pixels>, held: bool) -> Option<Point<Pixels>> {
        if !held {
            self.release();
            return None;
        }
        self.held = true;
        if !self.on_map {
            return None;
        }
        if !self.moved && self.from.is_some_and(|from| within_slop(from, at)) {
            return None;
        }
        self.moved = true;
        self.from.replace(at).map(|from| at - from)
    }
}

/// Whether `at` is still close enough to a press at `from` for a click.
fn within_slop(from: Point<Pixels>, at: Point<Pixels>) -> bool {
    let by = at - from;
    f64::from(by.x).hypot(f64::from(by.y)) <= CLICK_SLOP_PX
}

/// The trains on lines in `visible`: the ones drawn, and counted in the status bar.
fn shown_trains<'a>(
    visible: &'a BTreeSet<Line>,
    trains: &'a [MovingTrain],
) -> impl Iterator<Item = &'a MovingTrain> + 'a {
    trains.iter().filter(|m| visible.contains(&m.train.line))
}

/// Whether any train on a line in `visible` is moving at `now`.
fn any_moving(visible: &BTreeSet<Line>, trains: &[MovingTrain], now: Timestamp) -> bool {
    shown_trains(visible, trains).any(|m| m.motion.as_ref().is_some_and(|mo| mo.is_moving(now)))
}

/// Returns the viewport for a map drawn in `bounds`, and records it (and where the map is) in
/// `camera` so input handlers can use it. Before the first paint, or after a reset, it fits the
/// whole network; afterwards it keeps centre and zoom and just adopts the new size.
///
/// The network, train and name layers all call this with the same bounds, so they always agree.
/// `MapView::render` calls it first with the map's bounds (the window less the line panel), which
/// are the same, to place and hit-test the trains before they're painted.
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

#[cfg(test)]
mod tests {
    use gpui::point;
    use tube_core::{Location, StationId, Stop, TrackPos};

    use super::*;
    use crate::NETWORK_JSON;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn press_on_map_pans_by_each_move() {
        let mut drag = Drag::default();
        drag.press(at(10.0, 10.0));
        assert!(drag.held);
        assert_eq!(drag.move_to(at(15.0, 12.0), true), Some(at(5.0, 2.0)));
        assert_eq!(drag.move_to(at(14.0, 12.0), true), Some(at(-1.0, 0.0)));
        drag.release();
        assert_eq!(drag, Drag::default());
        assert_eq!(drag.move_to(at(20.0, 20.0), false), None);
    }

    #[test]
    fn press_on_panel_dragged_onto_map_does_not_pan() {
        let mut drag = Drag::default();
        // Pressed on the panel: the map only sees the panel's moves, then its own.
        drag.leave(true);
        assert!(drag.held);
        assert_eq!(drag.move_to(at(100.0, 50.0), true), None);
        assert_eq!(drag.move_to(at(90.0, 50.0), true), None);
        // No tooltip while the button is down, wherever it was pressed.
        assert!(drag.held);
        drag.release();
        assert!(!drag.held);
    }

    #[test]
    fn drag_from_map_resumes_after_crossing_the_panel_without_a_jump() {
        let mut drag = Drag::default();
        drag.press(at(10.0, 10.0));
        assert_eq!(drag.move_to(at(20.0, 10.0), true), Some(at(10.0, 0.0)));
        drag.leave(true);
        // Back on the map far from where it left: no pan for the gap, then pans again.
        assert_eq!(drag.move_to(at(200.0, 10.0), true), None);
        assert_eq!(drag.move_to(at(190.0, 10.0), true), Some(at(-10.0, 0.0)));
    }

    #[test]
    fn button_up_off_the_map_ends_the_drag() {
        let mut drag = Drag::default();
        drag.press(at(10.0, 10.0));
        // Seen over the panel with the button up (released outside the window, say).
        drag.leave(false);
        assert_eq!(drag, Drag::default());
        // A later press on the panel dragged onto the map doesn't pan.
        drag.leave(true);
        assert_eq!(drag.move_to(at(50.0, 50.0), true), None);
        assert_eq!(drag.move_to(at(40.0, 50.0), true), None);
        // Moving with the button up also ends a drag.
        drag.press(at(10.0, 10.0));
        assert_eq!(drag.move_to(at(12.0, 10.0), false), None);
        assert_eq!(drag, Drag::default());
    }

    #[test]
    fn small_wobble_is_a_click_and_does_not_pan() {
        let mut drag = Drag::default();
        assert!(!drag.is_click(at(10.0, 10.0)), "never pressed");
        drag.press(at(10.0, 10.0));
        assert!(drag.is_click(at(10.0, 10.0)));
        // Exactly the slop away, in both directions, is still within it.
        assert_eq!(drag.move_to(at(14.0, 10.0), true), None);
        assert_eq!(drag.move_to(at(6.0, 10.0), true), None);
        assert!(drag.is_click(at(10.0, 14.0)));
        // Let go further away without a move in between.
        assert!(!drag.is_click(at(10.0, 14.5)));
    }

    #[test]
    fn passing_the_slop_pans_the_whole_way_once_and_is_no_click() {
        let mut drag = Drag::default();
        drag.press(at(10.0, 10.0));
        assert_eq!(drag.move_to(at(13.0, 10.0), true), None);
        assert_eq!(drag.move_to(at(15.0, 10.0), true), Some(at(5.0, 0.0)));
        // Small moves pan now, and coming back to the press doesn't make it a click again.
        assert_eq!(drag.move_to(at(14.0, 10.0), true), Some(at(-1.0, 0.0)));
        assert_eq!(drag.move_to(at(10.0, 10.0), true), Some(at(-4.0, 0.0)));
        assert!(!drag.is_click(at(10.0, 10.0)));
    }

    #[test]
    fn press_that_left_the_map_or_began_off_it_is_no_click() {
        let mut drag = Drag::default();
        drag.press(at(10.0, 10.0));
        drag.leave(true);
        assert!(!drag.is_click(at(10.0, 10.0)));
        assert_eq!(drag.move_to(at(11.0, 10.0), true), None);
        assert!(!drag.is_click(at(11.0, 10.0)));
        // Back on the map it pans at once, however small the move.
        assert_eq!(drag.move_to(at(12.0, 10.0), true), Some(at(1.0, 0.0)));

        let mut drag = Drag::default();
        drag.leave(true);
        assert_eq!(drag.move_to(at(10.0, 10.0), true), None);
        assert!(!drag.is_click(at(10.0, 10.0)));
    }

    #[test]
    fn only_the_first_press_of_a_run_can_be_a_click() {
        let mut press = Press::default();
        assert!(!press.is_first());
        assert!(!press.down(1));
        assert!(press.is_first());
        assert!(press.down(2), "a double-click");
        assert!(!press.is_first());
        assert!(!press.down(3), "zooms once");
        assert!(!press.is_first());
        assert!(!press.down(1), "a new run");
        assert!(press.is_first());
    }

    #[test]
    fn run_begun_on_the_follow_card_is_not_a_double_click() {
        let mut press = Press::default();
        press.down(1);
        // The card's close button was pressed, then the map where the card was.
        assert!(!press.down_on_card(1));
        assert!(!press.is_on_map(), "the button closes the card");
        assert!(!press.down(2));
        assert!(!press.is_first());
        assert!(!press.down(3));
        // Or the card stayed, and was pressed again.
        assert!(!press.down_on_card(2));
        assert!(!press.is_on_map());
    }

    #[test]
    fn double_click_on_a_train_the_follow_card_then_covers_still_zooms() {
        let mut press = Press::default();
        press.down(1);
        assert!(press.is_first(), "follows, which shows the card");
        assert!(press.down_on_card(2), "zooms");
        assert!(press.is_on_map(), "the button under it does nothing");
        assert!(!press.down_on_card(3), "zooms once");
        assert!(press.is_on_map());
        // A later press on the card is the card's own.
        assert!(!press.down_on_card(1));
        assert!(!press.is_on_map());
    }

    #[test]
    fn press_that_brings_the_window_to_the_front_is_no_click() {
        let mut press = Press::default();
        press.down(1);
        press.raise_window();
        assert!(!press.is_first());
        assert!(press.down(2), "a double-click still zooms");
        assert!(press.raised_window, "and does the click left out");
        // The next press is an ordinary one.
        press.down(1);
        assert!(press.is_first());
    }

    #[test]
    fn scrolls_zoom_pan_or_do_nothing() {
        let lines = |x, y| scroll_move(ScrollDelta::Lines(point(x, y)));
        let pixels = |x, y| scroll_move(ScrollDelta::Pixels(at(x, y)));
        assert_eq!(lines(0.0, 2.0), Some(ScrollMove::Zoom(1.0)));
        assert_eq!(lines(3.0, 0.0), None);
        assert_eq!(pixels(3.0, -2.0), Some(ScrollMove::Pan(3.0, -2.0)));
        // Fingers resting on the trackpad: no pan, so following goes on.
        assert_eq!(pixels(0.0, 0.0), None);
    }

    fn now() -> Timestamp {
        "2026-12-01T12:00:00Z".parse().expect("valid timestamp")
    }

    /// A `line` train between Gloucester Road and South Kensington, due there in a minute.
    fn moving_train(line: Line, network: &Network) -> MovingTrain {
        let south_kensington = StationId::new("940GZZLUSKS");
        let train = Train {
            line,
            vehicle_id: "1".to_owned(),
            destination: None,
            location: Location::Unknown,
            prediction_ids: Vec::new(),
            timeline: vec![Stop {
                station: south_kensington.clone(),
                eta: now() + jiff::SignedDuration::from_secs(60),
            }],
        };
        let start = TrackPos {
            line,
            from: StationId::new("940GZZLUGTR"),
            to: south_kensington,
            progress: 0.5,
        };
        let motion = Motion::new(start, now(), &train, network, DWELL_S);
        MovingTrain {
            train,
            motion: Some(motion),
        }
    }

    #[test]
    fn click_follows_a_train_and_empty_map_stops() {
        assert_eq!(click_effect(Some(Under::Train(3))), ClickEffect::Follow(3));
        assert_eq!(click_effect(Some(Under::Empty)), ClickEffect::StopFollowing);
        assert_eq!(click_effect(Some(Under::Station(3))), ClickEffect::Nothing);
        assert_eq!(click_effect(None), ClickEffect::Nothing);
    }

    #[test]
    fn zoom_is_centred_on_the_followed_train() {
        let p = |x: f64| ScreenPx { x, y: 1.0 };
        let (train, pointer, middle) = (p(1.0), p(2.0), p(3.0));
        assert_eq!(zoom_anchor(false, None, Some(pointer), middle), pointer);
        assert_eq!(zoom_anchor(false, None, None, middle), middle);
        assert_eq!(zoom_anchor(true, Some(train), Some(pointer), middle), train);
        // The followed train is missing: not the pointer either.
        assert_eq!(zoom_anchor(true, None, Some(pointer), middle), middle);
    }

    #[test]
    fn hiding_its_line_ends_following() {
        let network = Network::parse(NETWORK_JSON).expect("embedded network parses");
        let follow = Follow::new(0, moving_train(Line::Circle, &network).train);
        assert!(!is_hidden(&follow, &[Line::Circle, Line::District].into()));
        assert!(is_hidden(&follow, &[Line::District].into()));
    }

    #[test]
    fn followed_train_stays_in_the_middle_as_it_moves_and_the_map_zooms() {
        const FRAMES: i64 = 1000;
        let network = Network::parse(NETWORK_JSON).expect("embedded network parses");
        let train = moving_train(Line::District, &network);
        let motion = train.motion.expect("the train was placed");
        let geometry = Geometry::new(network);
        let mut viewport = Viewport {
            center: LatLon {
                lat: 51.495,
                lon: -0.176,
            },
            zoom: 16.0,
            width: 960.0,
            height: 772.0,
        };
        let middle = ScreenPx {
            x: viewport.width / 2.0,
            y: viewport.height / 2.0,
        };
        let mut chase = Chase::default();
        let mut moves = 0;
        for frame in 0..FRAMES {
            let t = now() + jiff::SignedDuration::from_millis(33 * frame);
            let point = |viewport: &Viewport| {
                geometry
                    .position(&motion.position_at(t), viewport)
                    .expect("the train is on the map")
            };
            // Zoomed all the way in halfway through, as the app does it.
            if frame == FRAMES / 2 {
                let train = point(&viewport);
                viewport.zoom_around(train, 1.0);
            }
            let at = point(&viewport);
            let offset = ScreenPx {
                x: at.x - middle.x,
                y: at.y - middle.y,
            };
            if let Some((dx, dy)) = chase.step(offset, t) {
                viewport.pan_by(dx, dy);
                moves += 1;
            }
            let at = point(&viewport);
            let off = (at.x - middle.x).abs().max((at.y - middle.y).abs());
            assert!(frame < 20 || off < 1.0, "{off} px off at frame {frame}");
        }
        // It does move the map, but only for whole pixels, not on every frame.
        assert!((50..FRAMES * 3 / 4).contains(&moves), "{moves} moves");
    }

    #[test]
    fn only_trains_on_shown_lines_count_and_animate() {
        let network = Network::parse(NETWORK_JSON).expect("embedded network parses");
        let district = moving_train(Line::District, &network);
        let circle = moving_train(Line::Circle, &network);
        assert!(district.motion.as_ref().is_some_and(|m| m.is_moving(now())));
        let trains = [district, circle];
        let all: BTreeSet<Line> = Line::ALL.into_iter().collect();
        assert_eq!(shown_trains(&all, &trains).count(), 2);
        let no_district: BTreeSet<Line> = all
            .iter()
            .copied()
            .filter(|&l| l != Line::District)
            .collect();
        let shown: Vec<Line> = shown_trains(&no_district, &trains)
            .map(|m| m.train.line)
            .collect();
        assert_eq!(shown, vec![Line::Circle]);
        // Only the District train moves: hidden, it's no reason for a frame.
        assert!(any_moving(&[Line::District].into(), &trains[..1], now()));
        assert!(!any_moving(&no_district, &trains[..1], now()));
        assert!(any_moving(&no_district, &trains, now()));
        assert!(!any_moving(&BTreeSet::new(), &trains, now()));
        assert_eq!(shown_trains(&BTreeSet::new(), &trains).count(), 0);
    }
}
