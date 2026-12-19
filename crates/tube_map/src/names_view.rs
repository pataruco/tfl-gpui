//! Station names (M8) as a view of their own, drawn above the trains.
//!
//! `MapView` embeds it with `.cached(…)` after the trains canvas, so names sit on top of trains
//! but are not repainted on animation frames. It's redrawn only when it's notified (pan, zoom,
//! reset, light or dark mode, a new placement) or when its size changes.
//!
//! Two caches make pan and zoom cheap: every name is shaped once, and the placement for all
//! zoom levels is computed once. Neither is ever redone on pan or zoom:
//!
//! - shaped names are redone on a light or dark change, because the text colour is baked into
//!   their runs;
//! - the placement is redone only when the label sizes or the visible lines change.
//!
//! Placing takes about 200 ms in a debug build and 20 ms in a release build, more than a frame,
//! so it runs on GPUI's background threads. No names are drawn until it's done.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    ShapedLine, SharedString, Subscription, Task, TextRun, Window, canvas, div, font, prelude::*,
    px,
};
use tube_core::{
    FONT_PX, Geometry, LabelParams, LabelSize, Line, Network, Placement, StationId, display_name,
};

use crate::map_view::{Camera, resolve_viewport};
use crate::names_layer::{self, label_size};
use crate::network_layer::Theme;

/// The font names are drawn in: the system UI font (San Francisco on macOS), regular (rule 2).
const FONT_FAMILY: &str = ".SystemUIFont";

/// Every station's name, shaped, and the label box it needs.
struct Shaped {
    lines: HashMap<StationId, ShapedLine>,
    sizes: HashMap<StationId, LabelSize>,
}

/// Station names, placed once and drawn through the shared camera.
pub struct NamesView {
    geometry: Arc<Geometry>,
    camera: Rc<Cell<Camera>>,
    /// Each station's shaped name, in the current theme's colour.
    shaped: Rc<HashMap<StationId, ShapedLine>>,
    /// The label boxes the placement is (or is being) computed for.
    sizes: Arc<HashMap<StationId, LabelSize>>,
    /// The visible lines the placement is (or is being) computed for.
    placed_for: BTreeSet<Line>,
    /// `None` while placing: no names are drawn until it's done.
    placement: Option<Rc<Placement>>,
    /// The placement being computed. Dropping it discards the result; a compute that has
    /// already started still runs to the end on its background thread.
    placing: Task<()>,
    _appearance: Subscription,
}

impl std::fmt::Debug for NamesView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NamesView")
            .field("shaped", &self.shaped.len())
            .field("placed", &self.placement.is_some())
            .field("camera", &self.camera.get())
            .finish_non_exhaustive()
    }
}

impl NamesView {
    /// Creates the view: shapes every name now and starts placing them in the background. It
    /// shapes the names again when macOS switches between light and dark mode.
    pub fn new(
        geometry: Arc<Geometry>,
        camera: Rc<Cell<Camera>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |view, window, cx| {
            view.reshape(window, cx);
            cx.notify();
        });
        let Shaped { lines, sizes } = shape_names(geometry.network(), window);
        let sizes = Arc::new(sizes);
        let placed_for = geometry.visible().clone();
        let placing = spawn_placement(Arc::clone(&geometry), Arc::clone(&sizes), cx);
        Self {
            geometry,
            camera,
            shaped: Rc::new(lines),
            sizes,
            placed_for,
            placement: None,
            placing,
            _appearance: appearance,
        }
    }

    /// Shapes every name again in the window's current colours. Widths don't depend on colour,
    /// so this places again only if a size changed.
    fn reshape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Shaped { lines, sizes } = shape_names(self.geometry.network(), window);
        self.shaped = Rc::new(lines);
        if *self.sizes != sizes {
            self.sizes = Arc::new(sizes);
            self.place_again(cx);
        }
    }

    /// Drops the current placement and starts computing a new one for the current sizes and
    /// visible lines.
    fn place_again(&mut self, cx: &mut Context<Self>) {
        self.placement = None;
        self.placed_for = self.geometry.visible().clone();
        self.placing = spawn_placement(Arc::clone(&self.geometry), Arc::clone(&self.sizes), cx);
    }

    /// Draws names for `geometry` from now on. Called when the visible lines change (M10); the
    /// next render places the names again.
    pub fn set_geometry(&mut self, geometry: Arc<Geometry>, cx: &mut Context<Self>) {
        self.geometry = geometry;
        cx.notify();
    }
}

impl Render for NamesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Capsules move when the visible lines change (M10), so names must be placed again.
        if *self.geometry.visible() != self.placed_for {
            self.place_again(cx);
        }
        let theme = Theme::for_window(window);
        let geometry = Arc::clone(&self.geometry);
        let camera = Rc::clone(&self.camera);
        let shaped = Rc::clone(&self.shaped);
        let placement = self.placement.clone();
        // The canvas registers no mouse handlers, so drags and scrolls reach `MapView`.
        div().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, cx| {
                    let Some(placement) = placement else {
                        return;
                    };
                    if let Some(viewport) = resolve_viewport(&camera, geometry.network(), bounds) {
                        names_layer::paint(
                            geometry.network(),
                            placement.at(viewport.zoom),
                            &shaped,
                            &viewport,
                            bounds,
                            &theme,
                            window,
                            cx,
                        );
                    }
                },
            )
            .size_full(),
        )
    }
}

/// Shapes every station's display name once, at [`FONT_PX`] in the system UI font and the
/// window's label colour, and measures its label box (rule 2).
fn shape_names(network: &Network, window: &Window) -> Shaped {
    let start = Instant::now();
    let colour = Theme::for_window(window).label_text;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the font size is 11 px, exact in f32"
    )]
    let font_size = px(FONT_PX as f32);
    let text_system = window.text_system();
    let mut lines = HashMap::new();
    let mut sizes = HashMap::new();
    for station in network.stations() {
        let name = display_name(&station.name);
        if name.is_empty() {
            continue;
        }
        let run = TextRun {
            len: name.len(),
            font: font(FONT_FAMILY),
            color: colour,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = text_system.shape_line(SharedString::from(name), font_size, &[run], None);
        sizes.insert(station.id.clone(), label_size(f32::from(line.width())));
        lines.insert(station.id.clone(), line);
    }
    tracing::info!(
        names = lines.len(),
        ms = millis(start.elapsed()),
        "shaped station names"
    );
    Shaped { lines, sizes }
}

/// Places every name for every zoom level on GPUI's background threads, then hands the result
/// to the view and redraws it. Dropping the returned task cancels the hand-over.
fn spawn_placement(
    geometry: Arc<Geometry>,
    sizes: Arc<HashMap<StationId, LabelSize>>,
    cx: &mut Context<NamesView>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let (placement, elapsed) = cx
            .background_spawn(async move {
                let start = Instant::now();
                let placement = Placement::compute(&geometry, &*sizes, &LabelParams::default());
                (placement, start.elapsed())
            })
            .await;
        tracing::info!(ms = millis(elapsed), "placed station names");
        // An error only means the view is gone, so there's nothing left to draw.
        let _ = this.update(cx, |view, cx| {
            view.placement = Some(Rc::new(placement));
            cx.notify();
        });
    })
}

/// A duration in milliseconds, for logs.
fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
