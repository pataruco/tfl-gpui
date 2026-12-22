//! OpenStreetMap street tiles under the network (M11), as a view of its own.
//!
//! `MapView` embeds it with `.cached(…)`, like the network, so a frame that only moves trains
//! replays the tiles for free. It renders again when it's notified (pan, zoom, reset, a tile
//! arriving, the map toggle, light or dark mode) or when its size changes, and each render
//! works out which tiles are in view and starts loading the missing ones.
//!
//! Loading a tile is a background job: read it from the disk cache, ask the server only if it's
//! missing or stale (a stale tile is shown first, then checked with `If-None-Match`), store
//! what came back, and decode the PNG. At most four jobs run at once and a started job is never
//! cancelled ([`FetchQueue`]). When the server answers busy (429 or 5xx) or can't be reached,
//! no job asks it for anything until the queue's pause is over. Decoded tiles live in an LRU; a tile still loading is drawn as a
//! blown-up part of the nearest ancestor already in memory.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, ContentMask, Corners, Image, ImageFormat, Pixels, Point, RenderImage, Subscription,
    SvgRenderer, Window, canvas, div, fill, point, prelude::*, px, size,
};
use jiff::Timestamp;
use tube_core::{
    DISK_CACHE_MAX_BYTES, DiskCache, FetchOutcome, FetchQueue, FetchResult, Freshness, Geometry,
    Lru, MAX_ZOOM, MIN_ZOOM, TileClient, TileId, TileMeta, TileRect, freshness,
};

use crate::map_view::{Camera, resolve_viewport};
use crate::network_layer::Theme;

/// Identifies this app to OpenStreetMap's tile server: a distinct, stable name and version, as
/// the tile policy asks. No contact address, by choice; the policy makes one optional.
pub const TILE_USER_AGENT: &str = "tfl-gpui/0.1";

/// Decoded tiles kept in memory. One window needs 20 to 80; each is 256 KiB of pixels plus its
/// copy on the GPU, so this holds about 32 MiB.
const MEMORY_TILES: usize = 128;

/// How many zoom levels up to look for a placeholder: from the most zoomed-in level to the
/// least, so zooming all the way out still finds one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the zoom range is 7 levels"
)]
const PLACEHOLDER_LEVELS: u8 = (MAX_ZOOM - MIN_ZOOM) as u8;

/// Where tiles are cached on disk, under the user's Caches folder; `None` without a `HOME`,
/// and then tiles are only kept in memory.
fn cache_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join("Library/Caches/tfl-gpui/tiles"))
}

/// One tile to draw: `tile`'s place on screen, filled from `image` of tile `source`, which is
/// `tile` itself or the ancestor standing in for it.
struct Draw {
    tile: TileId,
    source: TileId,
    image: Arc<RenderImage>,
}

/// The street tiles, drawn through the shared camera.
pub struct TileView {
    /// Only for the first fit, should the tiles paint before anything else has.
    geometry: Arc<Geometry>,
    camera: Rc<Cell<Camera>>,
    source: Arc<TileSource>,
    queue: FetchQueue,
    images: Lru<TileId, Arc<RenderImage>>,
    /// The tiles in view and the ancestors drawn for them: never evicted from `images`.
    pinned: HashSet<TileId>,
    /// Whether the map toggle is on.
    enabled: bool,
    _appearance: Subscription,
}

impl std::fmt::Debug for TileView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileView")
            .field("enabled", &self.enabled)
            .field("images", &self.images.len())
            .field("in_flight", &self.queue.in_flight())
            .field("halted", &self.queue.halted())
            .finish_non_exhaustive()
    }
}

impl TileView {
    /// Creates the view, showing the tiles if `enabled`, and, in the background, trims the disk
    /// cache once. It redraws itself when macOS switches between light and dark mode.
    pub fn new(
        geometry: Arc<Geometry>,
        camera: Rc<Cell<Camera>>,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |_, _, cx| cx.notify());
        let source = Arc::new(TileSource {
            client: TileClient::new(TILE_USER_AGENT),
            disk: cache_dir().map(DiskCache::new),
        });
        if let Some(disk) = source.disk.clone() {
            cx.background_spawn(async move {
                match disk.prune(Timestamp::now(), DISK_CACHE_MAX_BYTES) {
                    Ok(pruned) => tracing::info!(
                        removed = pruned.removed,
                        kept_mib = pruned.kept_bytes / (1024 * 1024),
                        "pruned the tile cache"
                    ),
                    Err(e) => tracing::warn!("couldn't prune the tile cache: {e}"),
                }
            })
            .detach();
        }
        Self {
            geometry,
            camera,
            source,
            queue: FetchQueue::default(),
            images: Lru::new(MEMORY_TILES),
            pinned: HashSet::new(),
            enabled,
            _appearance: appearance,
        }
    }

    /// Shows the tiles or hides them. Hidden, nothing new is loaded; jobs already running
    /// finish, but what they bring is thrown away.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        cx.notify();
    }

    /// Works out the tiles in view for the camera `MapView::render` just set, what to draw for
    /// each, and starts loading the missing ones.
    fn plan(&mut self, cx: &mut Context<Self>) -> Vec<Draw> {
        self.pinned.clear();
        let wanted = match self.camera.get().viewport() {
            Some(viewport) if self.enabled => viewport.visible_tiles(),
            _ => Vec::new(),
        };
        let mut draws = Vec::with_capacity(wanted.len());
        for &tile in &wanted {
            self.pinned.insert(tile);
            let images = &mut self.images;
            let found = (0..=PLACEHOLDER_LEVELS)
                .filter_map(|levels| tile.ancestor(levels))
                .find_map(|source| Some((source, Arc::clone(images.get(&source)?))));
            if let Some((source, image)) = found {
                self.pinned.insert(source);
                draws.push(Draw {
                    tile,
                    source,
                    image,
                });
            }
        }
        self.queue.set_wanted(wanted);
        self.pump(cx);
        draws
    }

    /// Starts jobs for wanted tiles until the queue is full.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        while let Some(tile) = self.queue.next(now, |t| self.images.contains(&t)) {
            self.spawn_job(tile, cx);
        }
    }

    /// Loads `tile` in the background: from disk, then from the server if it's missing or
    /// stale and fetching isn't halted or paused. Each image is handed to the view as it comes.
    fn spawn_job(&self, tile: TileId, cx: &mut Context<Self>) {
        let source = Arc::clone(&self.source);
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let cached = {
                let (source, svg) = (Arc::clone(&source), svg.clone());
                cx.background_spawn(async move { source.read(tile, svg) })
                    .await
            };
            let fresh = cached
                .as_ref()
                .is_some_and(|c| freshness(&c.meta, Timestamp::now()) == Freshness::Fresh);
            let shown = cached.as_ref().map(|c| Arc::clone(&c.image));
            // An error from `update` only means the view is gone: nothing left to do.
            let Ok(may_fetch) = this.update(cx, |view, cx| {
                if let Some(image) = shown.clone() {
                    view.show(tile, image, cx);
                }
                view.queue.may_fetch(Instant::now())
            }) else {
                return;
            };
            if fresh || !may_fetch {
                let outcome = if shown.is_some() {
                    FetchOutcome::Loaded
                } else {
                    FetchOutcome::Failed
                };
                let _ = this.update(cx, |view, cx| view.finish(tile, outcome, cx));
                return;
            }
            let fetched = cx
                .background_spawn(async move { source.fetch(tile, cached.as_ref(), svg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(image) = fetched.image {
                    view.show(tile, image, cx);
                }
                if fetched.busy {
                    view.queue.back_off(Instant::now(), fetched.retry_after);
                }
                view.finish(tile, fetched.outcome, cx);
            });
        })
        .detach();
    }

    /// Keeps `image` as `tile` and redraws, freeing whatever it pushes out of memory. Thrown
    /// away if the map was turned off meanwhile.
    fn show(&mut self, tile: TileId, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let pinned = &self.pinned;
        for (_, old) in self.images.insert(tile, image, |t| pinned.contains(t)) {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    /// Records how `tile`'s job ended and starts the next ones.
    fn finish(&mut self, tile: TileId, outcome: FetchOutcome, cx: &mut Context<Self>) {
        let was_halted = self.queue.halted();
        self.queue.done(tile, outcome, Instant::now());
        if self.queue.halted() && !was_halted {
            tracing::error!(
                "OpenStreetMap refused tile {tile}; its User-Agent may be blocked, so no more \
                 tiles will be fetched this session"
            );
        }
        self.pump(cx);
    }
}

impl Render for TileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let draws = self.plan(cx);
        let geometry = Arc::clone(&self.geometry);
        let camera = Rc::clone(&self.camera);
        // The canvas registers no mouse handlers, so drags and scrolls reach `MapView`.
        div().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    if draws.is_empty() {
                        return;
                    }
                    let Some(viewport) = resolve_viewport(&camera, geometry.network(), bounds)
                    else {
                        return;
                    };
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        for draw in draws {
                            let rect = screen(viewport.tile_rect(draw.tile), bounds.origin);
                            let from = screen(viewport.tile_rect(draw.source), bounds.origin);
                            // `paint_image` draws only where `rect` and `from` overlap, so an
                            // ancestor shows just the part over this tile, blown up. An error
                            // means the GPU atlas is full: skip the tile this frame.
                            let _ = window.paint_image(
                                rect,
                                from,
                                Corners::default(),
                                draw.image,
                                0,
                                false,
                            );
                        }
                        if let Some(dim) = theme.tile_dim {
                            window.paint_quad(fill(bounds, dim));
                        }
                    });
                },
            )
            .size_full(),
        )
    }
}

/// `rect` in map pixels as GPUI bounds in the window, for a map whose top-left is `origin`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "screen positions are far inside f32's range"
)]
fn screen(rect: TileRect, origin: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        origin + point(px(rect.left as f32), px(rect.top as f32)),
        size(
            px((rect.right - rect.left) as f32),
            px((rect.bottom - rect.top) as f32),
        ),
    )
}

/// A tile read from disk and decoded.
struct Cached {
    png: Vec<u8>,
    meta: TileMeta,
    image: Arc<RenderImage>,
}

/// How a request to the server ended.
struct Fetched {
    /// A new image, if one came.
    image: Option<Arc<RenderImage>>,
    outcome: FetchOutcome,
    /// Whether the server was busy or out of reach: the whole queue then pauses.
    busy: bool,
    /// How long the server asked us to wait, if it said.
    retry_after: Option<Duration>,
}

impl Fetched {
    fn new(image: Option<Arc<RenderImage>>, outcome: FetchOutcome) -> Self {
        Self {
            image,
            outcome,
            busy: false,
            retry_after: None,
        }
    }
}

/// Where tiles come from: the server and, if there's a `HOME`, the disk cache. Its methods
/// block, so they run on background threads.
struct TileSource {
    client: TileClient,
    disk: Option<DiskCache>,
}

impl TileSource {
    /// Reads `tile` from disk and decodes it. A PNG that won't decode is deleted, so it's
    /// fetched again.
    fn read(&self, tile: TileId, svg: SvgRenderer) -> Option<Cached> {
        let disk = self.disk.as_ref()?;
        let (png, meta) = disk.get(tile)?;
        match decode(png.clone(), svg) {
            Ok(image) => Some(Cached { png, meta, image }),
            Err(e) => {
                tracing::debug!("deleting cached tile {tile} that won't decode: {e}");
                if let Err(e) = disk.remove(tile) {
                    tracing::debug!("couldn't delete cached tile {tile}: {e}");
                }
                None
            }
        }
    }

    /// Asks the server for `tile`, only for changes if it's `cached`, then stores and decodes
    /// what came back.
    fn fetch(&self, tile: TileId, cached: Option<&Cached>, svg: SvgRenderer) -> Fetched {
        match self.client.fetch(tile, cached.map(|c| &c.meta)) {
            Ok(FetchResult::New(png, meta)) => {
                self.store(tile, &png, &meta);
                match decode(png, svg) {
                    Ok(image) => Fetched::new(Some(image), FetchOutcome::Loaded),
                    Err(e) => {
                        tracing::warn!("tile {tile} from the server won't decode: {e}");
                        Fetched::new(None, FetchOutcome::Failed)
                    }
                }
            }
            Ok(FetchResult::NotModified(meta)) => {
                if let Some(cached) = cached {
                    self.store(tile, &cached.png, &meta);
                }
                Fetched::new(None, FetchOutcome::Loaded)
            }
            Err(e) => {
                tracing::warn!(status = ?e.status(), retry_after = ?e.retry_after(), "{e}");
                Fetched {
                    image: None,
                    outcome: FetchOutcome::failed(e.status()),
                    busy: e.is_busy(),
                    retry_after: e.retry_after(),
                }
            }
        }
    }

    /// Writes `tile` to disk, if there's a disk cache; a failure only costs a refetch later.
    fn store(&self, tile: TileId, png: &[u8], meta: &TileMeta) {
        if let Some(disk) = &self.disk
            && let Err(e) = disk.put(tile, png, meta)
        {
            tracing::debug!("couldn't cache tile {tile}: {e}");
        }
    }
}

/// Decodes a PNG into an image GPUI can paint (BGRA pixels).
fn decode(png: Vec<u8>, svg: SvgRenderer) -> Result<Arc<RenderImage>, String> {
    Image::from_bytes(ImageFormat::Png, png)
        .to_image_data(svg)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_rect_is_offset_by_the_map_origin() {
        let rect = TileRect {
            left: -10.0,
            top: 20.0,
            right: 328.0,
            bottom: 358.0,
        };
        let bounds = screen(rect, point(px(5.0), px(30.0)));
        assert_eq!(bounds.origin, point(px(-5.0), px(50.0)));
        assert_eq!(bounds.size, size(px(338.0), px(338.0)));
    }

    #[test]
    fn placeholders_reach_across_the_whole_zoom_range() {
        assert_eq!(PLACEHOLDER_LEVELS, 7);
        let deepest = TileId {
            z: 17,
            x: 65489,
            y: 43_581,
        };
        assert_eq!(deepest.ancestor(PLACEHOLDER_LEVELS).map(|t| t.z), Some(10));
    }

    #[test]
    fn user_agent_names_only_the_app() {
        assert_eq!(TILE_USER_AGENT, "tfl-gpui/0.1");
    }
}
