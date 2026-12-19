//! The static part of the map — lines and stations — as a view of its own.
//!
//! `MapView` embeds it with `.cached(…)`, so GPUI replays its last drawing frame after frame
//! while only the trains move. It's redrawn only when it's notified (pan, zoom, reset, light or
//! dark mode) or when its size changes.
//!
//! The strands and capsules it draws depend on the whole zoom level and on the visible lines.
//! Every viewport change notifies this view, so crossing a whole zoom level always redraws it;
//! [`NetworkView::set_geometry`] notifies it when the visible lines change (M10).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Subscription, Window, canvas, div, prelude::*};
use tube_core::Geometry;

use crate::map_view::{Camera, resolve_viewport};
use crate::network_layer::{self, Theme};

/// Lines and stations, drawn through the shared camera.
pub struct NetworkView {
    geometry: Arc<Geometry>,
    camera: Rc<Cell<Camera>>,
    _appearance: Subscription,
}

impl std::fmt::Debug for NetworkView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkView")
            .field("camera", &self.camera.get())
            .finish_non_exhaustive()
    }
}

impl NetworkView {
    /// Creates the view; it redraws itself when macOS switches between light and dark mode.
    pub fn new(
        geometry: Arc<Geometry>,
        camera: Rc<Cell<Camera>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());
        Self {
            geometry,
            camera,
            _appearance: appearance,
        }
    }

    /// Draws the lines and stations of `geometry` from now on. Called when the visible lines
    /// change (M10).
    pub fn set_geometry(&mut self, geometry: Arc<Geometry>, cx: &mut Context<Self>) {
        self.geometry = geometry;
        cx.notify();
    }
}

impl Render for NetworkView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let geometry = Arc::clone(&self.geometry);
        let camera = Rc::clone(&self.camera);
        div().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    if let Some(viewport) = resolve_viewport(&camera, geometry.network(), bounds) {
                        network_layer::paint(&geometry, &viewport, bounds, &theme, window);
                    }
                },
            )
            .size_full(),
        )
    }
}
