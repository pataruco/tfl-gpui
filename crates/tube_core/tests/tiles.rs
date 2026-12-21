//! Street-map tiles (M11): which tiles are in view, how long a tile stays fresh, the disk cache,
//! the fetch queue and the image LRU. Nothing here touches the network.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use tube_core::{
    BACKOFF_MAX, BACKOFF_START, DEFAULT_TILE_LIFETIME, DiskCache, FetchOutcome, FetchQueue,
    Freshness, LatLon, Lru, MAX_IN_FLIGHT, RETRY_AFTER_MAX, TileId, TileMeta, Viewport, freshness,
    parse_retry_after, tile_url,
};

const CENTRAL_LONDON: LatLon = LatLon {
    lat: 51.5074,
    lon: -0.1278,
};

fn london(zoom: f64) -> Viewport {
    Viewport {
        center: CENTRAL_LONDON,
        zoom,
        width: 1200.0,
        height: 800.0,
    }
}

fn tile(z: u8, x: u32, y: u32) -> TileId {
    TileId { z, x, y }
}

fn days(n: i64) -> SignedDuration {
    SignedDuration::from_hours(24 * n)
}

fn now() -> Timestamp {
    "2026-12-19T14:15:02Z".parse().expect("valid timestamp")
}

/// A fresh, empty directory for one test, under the system temp dir.
fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tube_core_tiles_{}_{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// The 8-byte PNG signature followed by some filler: enough for the cache, which never decodes.
fn png(fill: u8, len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(len, fill);
    bytes
}

fn meta_expiring(at: Timestamp) -> TileMeta {
    TileMeta {
        fetched_at: at - days(1),
        expires_at: at,
        etag: Some("\"abc\"".to_owned()),
        last_modified: None,
    }
}

// --- Which tiles are in view -------------------------------------------------------------------

#[test]
fn visible_tiles_central_london() {
    let tiles = london(12.0).visible_tiles();
    assert_eq!(tiles.len(), 20);
    assert!(tiles.iter().all(|t| t.z == 12));
    let xs: Vec<u32> = tiles.iter().map(|t| t.x).collect();
    let ys: Vec<u32> = tiles.iter().map(|t| t.y).collect();
    assert_eq!(xs.iter().min(), Some(&2044));
    assert_eq!(xs.iter().max(), Some(&2048));
    assert_eq!(ys.iter().min(), Some(&1360));
    assert_eq!(ys.iter().max(), Some(&1363));
}

#[test]
fn fractional_zoom_scale() {
    let viewport = london(12.4);
    assert!((viewport.tile_scale() - 0.4_f64.exp2()).abs() < 1e-9);
    assert!((viewport.tile_scale() - 1.3195).abs() < 1e-4);
    let tiles = viewport.visible_tiles();
    assert!(tiles.iter().all(|t| t.z == 12));
    assert_eq!(tiles.len(), 20);
}

#[test]
fn zoom_12_6_still_needs_20_tiles() {
    // The left edge sits at tile x 2044.9996, just short of a boundary.
    let tiles = london(12.6).visible_tiles();
    assert_eq!(tiles.len(), 20);
    assert!(tiles.iter().all(|t| (2044..=2048).contains(&t.x)));
}

#[test]
fn zoom_17_tiles() {
    let tiles = london(17.0).visible_tiles();
    assert!(tiles.iter().all(|t| t.z == 17));
    let xs: Vec<u32> = tiles.iter().map(|t| t.x).collect();
    assert_eq!(xs.iter().min(), Some(&65487));
    assert_eq!(xs.iter().max(), Some(&65491));
    assert_eq!(tiles.len(), 20);
}

#[test]
fn centre_tile_comes_first() {
    let tiles = london(12.0).visible_tiles();
    assert_eq!(tiles[0], tile(12, 2046, 1362));
    // Corners come last.
    let last = tiles[tiles.len() - 1];
    assert!(last.x == 2044 || last.x == 2048);
    assert!(last.y == 1360 || last.y == 1363);
}

#[test]
fn visible_tiles_have_no_repeats() {
    let mut tiles = london(13.3).visible_tiles();
    let n = tiles.len();
    tiles.sort_by_key(|t| (t.x, t.y));
    tiles.dedup();
    assert_eq!(tiles.len(), n);
}

/// A 1200 × 800 window at zoom 10 centred on `lon` on London's latitude.
fn at_longitude(lon: f64) -> Viewport {
    Viewport {
        center: LatLon {
            lat: CENTRAL_LONDON.lat,
            lon,
        },
        zoom: 10.0,
        width: 1200.0,
        height: 800.0,
    }
}

#[test]
fn no_tiles_when_panned_wholly_west_of_the_world() {
    // Half the window is 600 px, about 0.82° at zoom 10.
    for lon in [-181.0, -185.0, -200.0, -400.0] {
        assert_eq!(at_longitude(lon).visible_tiles(), vec![], "lon {lon}");
    }
}

#[test]
fn no_tiles_when_panned_wholly_east_of_the_world() {
    for lon in [181.0, 185.0, 400.0] {
        assert_eq!(at_longitude(lon).visible_tiles(), vec![], "lon {lon}");
    }
}

#[test]
fn only_the_edge_column_when_half_off_the_world() {
    let west = at_longitude(-180.0).visible_tiles();
    assert_ne!(west, vec![]);
    assert!(west.iter().all(|t| t.x <= 2), "{west:?}");
    let east = at_longitude(180.0).visible_tiles();
    assert_ne!(east, vec![]);
    assert!(east.iter().all(|t| t.x >= 1021 && t.x < 1024), "{east:?}");
}

#[test]
fn tiles_cover_the_window_without_seams() {
    let viewport = london(12.4);
    let tiles = viewport.visible_tiles();
    for t in &tiles {
        let rect = viewport.tile_rect(*t);
        // Each edge is rounded to a whole pixel on its own.
        for edge in [rect.left, rect.top, rect.right, rect.bottom] {
            assert_eq!(edge, edge.round());
        }
        let size = 256.0 * viewport.tile_scale();
        assert!((rect.right - rect.left - size).abs() <= 1.0);
        let east = tile(t.z, t.x + 1, t.y);
        if tiles.contains(&east) {
            assert_eq!(rect.right, viewport.tile_rect(east).left);
        }
        let south = tile(t.z, t.x, t.y + 1);
        if tiles.contains(&south) {
            assert_eq!(rect.bottom, viewport.tile_rect(south).top);
        }
    }
    let left = tiles.iter().map(|t| viewport.tile_rect(*t).left);
    let right = tiles.iter().map(|t| viewport.tile_rect(*t).right);
    assert!(left.fold(f64::INFINITY, f64::min) <= 0.0);
    assert!(right.fold(f64::NEG_INFINITY, f64::max) >= 1200.0);
}

#[test]
fn tile_rect_matches_to_screen() {
    let viewport = london(12.0);
    let centre = viewport.tile_rect(tile(12, 2046, 1362));
    let corner = viewport.to_screen(tube_core::unproject(
        tube_core::WorldPx {
            x: 2046.0 * 256.0,
            y: 1362.0 * 256.0,
        },
        12.0,
    ));
    assert_eq!(centre.left, corner.x.round());
    assert_eq!(centre.top, corner.y.round());
}

#[test]
fn parent_tile() {
    assert_eq!(
        tile(12, 2046, 1362).parent(),
        Some((tile(11, 1023, 681), (0, 0)))
    );
    assert_eq!(
        tile(12, 2047, 1363).parent(),
        Some((tile(11, 1023, 681), (1, 1)))
    );
    assert_eq!(tile(0, 0, 0).parent(), None);
}

#[test]
fn ancestor_rect_covers_its_children() {
    let viewport = london(12.4);
    let child = tile(12, 2046, 1362);
    let ancestor = child.ancestor(2).expect("z 12 has a z 10 ancestor");
    assert_eq!(ancestor, tile(10, 511, 340));
    let a = viewport.tile_rect(ancestor);
    let c = viewport.tile_rect(child);
    // Rounding moves each edge by at most half a pixel, so four rounded children differ by up to 4.
    assert!((a.right - a.left - 4.0 * (c.right - c.left)).abs() <= 4.0);
    assert!(a.left <= c.left && c.right <= a.right);
    assert!(a.top <= c.top && c.bottom <= a.bottom);
    assert_eq!(child.ancestor(0), Some(child));
    assert_eq!(child.ancestor(13), None);
}

#[test]
fn tile_url_template() {
    assert_eq!(
        tile_url(tile(12, 2046, 1362)),
        "https://tile.openstreetmap.org/12/2046/1362.png"
    );
}

// --- Freshness -----------------------------------------------------------------------------------

#[test]
fn fresh_within_max_age() {
    let fetched = now() - days(3);
    let meta = TileMeta::from_headers([("Cache-Control", "max-age=604800")], fetched);
    assert_eq!(meta.fetched_at, fetched);
    assert_eq!(meta.expires_at, fetched + days(7));
    assert_eq!(freshness(&meta, now()), Freshness::Fresh);
}

#[test]
fn stale_after_max_age() {
    let fetched = now() - days(8);
    let meta = TileMeta::from_headers([("Cache-Control", "max-age=604800")], fetched);
    assert_eq!(freshness(&meta, now()), Freshness::Stale);
}

#[test]
fn default_seven_days() {
    let headers: [(&str, &str); 0] = [];
    let six = TileMeta::from_headers(headers, now() - days(6));
    assert_eq!(freshness(&six, now()), Freshness::Fresh);
    let eight = TileMeta::from_headers(headers, now() - days(8));
    assert_eq!(freshness(&eight, now()), Freshness::Stale);
    assert_eq!(six.expires_at, now() - days(6) + DEFAULT_TILE_LIFETIME);
}

#[test]
fn short_max_age_is_not_raised() {
    // OSM sends about 27 hours; it must not become 7 days.
    let meta = TileMeta::from_headers(
        [(
            "cache-control",
            "max-age=96501, stale-while-revalidate=604800, stale-if-error=604800",
        )],
        now(),
    );
    assert_eq!(meta.expires_at, now() + SignedDuration::from_secs(96501));
    assert_eq!(
        freshness(&meta, now() + SignedDuration::from_hours(28)),
        Freshness::Stale
    );
}

#[test]
fn max_age_wins_over_expires() {
    let meta = TileMeta::from_headers(
        [
            ("Cache-Control", "public, max-age=60"),
            ("Expires", "Sun, 20 Dec 2026 16:05:25 GMT"),
            ("Date", "Sat, 19 Dec 2026 14:15:02 GMT"),
        ],
        now(),
    );
    assert_eq!(meta.expires_at, now() + SignedDuration::from_secs(60));
}

#[test]
fn age_is_subtracted() {
    let meta = TileMeta::from_headers([("cache-control", "max-age=100"), ("age", "40")], now());
    assert_eq!(meta.expires_at, now() + SignedDuration::from_secs(60));
    let older = TileMeta::from_headers([("cache-control", "max-age=100"), ("age", "400")], now());
    assert_eq!(older.expires_at, now());
    assert_eq!(freshness(&older, now()), Freshness::Stale);
}

#[test]
fn no_cache_and_no_store_mean_already_stale() {
    for value in [
        "no-cache",
        "no-store",
        "max-age=3600, no-cache",
        "No-Store, max-age=86400",
    ] {
        let meta = TileMeta::from_headers([("Cache-Control", value)], now());
        assert_eq!(meta.expires_at, now(), "{value}");
        assert_eq!(freshness(&meta, now()), Freshness::Stale, "{value}");
    }
    // Split over two headers, and winning over `Expires`.
    let meta = TileMeta::from_headers(
        [
            ("Cache-Control", "max-age=3600"),
            ("Cache-Control", "no-cache"),
            ("Expires", "Sun, 20 Dec 2026 16:05:25 GMT"),
        ],
        now(),
    );
    assert_eq!(meta.expires_at, now());
}

#[test]
fn expires_is_skew_corrected_with_date() {
    // The server's clock reads 14:15:02; ours is three hours ahead.
    let ours = now() + SignedDuration::from_hours(3);
    let meta = TileMeta::from_headers(
        [
            ("Expires", "Sat, 19 Dec 2026 15:15:02 GMT"),
            ("Date", "Sat, 19 Dec 2026 14:15:02 GMT"),
        ],
        ours,
    );
    assert_eq!(meta.expires_at, ours + SignedDuration::from_hours(1));
}

#[test]
fn expires_without_date_is_taken_as_is() {
    let meta = TileMeta::from_headers([("Expires", "Sat, 19 Dec 2026 15:15:02 GMT")], now());
    assert_eq!(meta.expires_at, now() + SignedDuration::from_hours(1));
}

#[test]
fn unreadable_expires_means_already_expired() {
    let meta = TileMeta::from_headers([("Expires", "0")], now());
    assert_eq!(meta.expires_at, now());
}

#[test]
fn validators_are_kept() {
    let meta = TileMeta::from_headers(
        [
            ("ETag", "\"f3f69eb7cba11d551c041582044a846d\""),
            ("Last-Modified", "Fri, 18 Dec 2026 10:00:00 GMT"),
        ],
        now(),
    );
    assert_eq!(
        meta.etag.as_deref(),
        Some("\"f3f69eb7cba11d551c041582044a846d\"")
    );
    assert_eq!(
        meta.last_modified.as_deref(),
        Some("Fri, 18 Dec 2026 10:00:00 GMT")
    );
}

#[test]
fn not_modified_refreshes_meta() {
    let old = TileMeta::from_headers(
        [("cache-control", "max-age=60"), ("etag", "\"a\"")],
        now() - days(2),
    );
    assert_eq!(freshness(&old, now()), Freshness::Stale);
    // A 304 that leaves the ETag out keeps the old one.
    let renewed = old.revalidated([("cache-control", "max-age=96501")], now());
    assert_eq!(renewed.etag.as_deref(), Some("\"a\""));
    assert_eq!(renewed.fetched_at, now());
    assert_eq!(renewed.expires_at, now() + SignedDuration::from_secs(96501));
    assert_eq!(freshness(&renewed, now()), Freshness::Fresh);
    // One that sends a new ETag replaces it.
    let changed = old.revalidated([("ETag", "\"b\"")], now());
    assert_eq!(changed.etag.as_deref(), Some("\"b\""));
}

// --- Disk cache ----------------------------------------------------------------------------------

#[test]
fn disk_round_trip() {
    let dir = temp_dir("round_trip");
    let cache = DiskCache::new(dir.clone());
    let id = tile(12, 2046, 1362);
    let bytes = png(7, 1000);
    let meta = TileMeta::from_headers(
        [("cache-control", "max-age=96501"), ("etag", "\"x\"")],
        now(),
    );
    assert!(cache.get(id).is_none());
    cache.put(id, &bytes, &meta).expect("put should work");
    let (got, got_meta) = cache.get(id).expect("the tile was just put");
    assert_eq!(got, bytes);
    assert_eq!(got_meta, meta);
    // Putting again replaces it.
    let newer = png(9, 500);
    cache.put(id, &newer, &meta).expect("put should work");
    assert_eq!(cache.get(id).expect("still there").0, newer);
    // One file per tile, and no temporary files left behind.
    let files: Vec<_> = std::fs::read_dir(cache.path(id).parent().expect("has a parent"))
        .expect("tile dir")
        .collect();
    assert_eq!(files.len(), 1);
    cache.remove(id).expect("remove should work");
    assert!(cache.get(id).is_none());
    cache.remove(id).expect("removing a missing entry is fine");
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn corrupt_entry_is_a_miss_and_removed() {
    let dir = temp_dir("corrupt");
    let cache = DiskCache::new(dir.clone());
    let id = tile(13, 4093, 2724);
    cache
        .put(id, &png(1, 300), &meta_expiring(now()))
        .expect("put should work");
    let path = cache.path(id);
    let whole = std::fs::read(&path).expect("entry exists");
    // Cut short: the header is fine but the PNG isn't all there... or isn't a PNG at all.
    for broken in [
        &whole[..5],
        &whole[..whole.len() - 300],
        b"garbage".as_slice(),
    ] {
        std::fs::write(&path, broken).expect("write");
        assert!(cache.get(id).is_none());
        assert!(!path.exists(), "a corrupt entry is deleted");
    }
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn concurrent_puts_leave_a_whole_entry() {
    let dir = temp_dir("concurrent");
    let cache = std::sync::Arc::new(DiskCache::new(dir.clone()));
    let id = tile(14, 8187, 5448);
    let handles: Vec<_> = (0..8_u8)
        .map(|n| {
            let cache = std::sync::Arc::clone(&cache);
            std::thread::spawn(move || {
                for _ in 0..20 {
                    cache
                        .put(id, &png(n, 4000), &meta_expiring(now()))
                        .expect("put should work");
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("thread");
    }
    let (bytes, _) = cache.get(id).expect("one of the writes won");
    assert_eq!(bytes.len(), 4000);
    assert!(bytes[8..].iter().all(|&b| b == bytes[8]));
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn prune_drops_long_expired_entries() {
    let dir = temp_dir("prune_expired");
    let cache = DiskCache::new(dir.clone());
    let old = tile(12, 1, 1);
    let recent = tile(12, 1, 2);
    let fresh = tile(12, 2, 1);
    cache
        .put(old, &png(1, 100), &meta_expiring(now() - days(31)))
        .expect("put");
    cache
        .put(recent, &png(1, 100), &meta_expiring(now() - days(29)))
        .expect("put");
    cache
        .put(fresh, &png(1, 100), &meta_expiring(now() + days(1)))
        .expect("put");
    let pruned = cache.prune(now(), u64::MAX).expect("prune should work");
    assert_eq!(pruned.removed, 1);
    assert!(cache.get(old).is_none());
    assert!(cache.get(recent).is_some());
    assert!(cache.get(fresh).is_some());
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn prune_keeps_the_newest_under_the_cap() {
    let dir = temp_dir("prune_cap");
    let cache = DiskCache::new(dir.clone());
    let ids: Vec<TileId> = (0..5).map(|x| tile(15, x, 0)).collect();
    for (n, id) in (0_i64..).zip(&ids) {
        let meta = TileMeta {
            fetched_at: now() - days(5 - n),
            expires_at: now() + days(1),
            etag: None,
            last_modified: None,
        };
        cache.put(*id, &png(1, 1000), &meta).expect("put");
    }
    let one = std::fs::metadata(cache.path(ids[0])).expect("entry").len();
    let pruned = cache.prune(now(), one * 2).expect("prune should work");
    assert_eq!(pruned.removed, 3);
    assert_eq!(pruned.kept_bytes, one * 2);
    // The two fetched most recently stay.
    assert!(ids[..3].iter().all(|id| cache.get(*id).is_none()));
    assert!(ids[3..].iter().all(|id| cache.get(*id).is_some()));
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn prune_drops_damaged_entries() {
    let dir = temp_dir("prune_damaged");
    let cache = DiskCache::new(dir.clone());
    let good = tile(12, 3, 1);
    let bad = tile(12, 3, 2);
    let short = tile(12, 3, 3);
    cache
        .put(good, &png(1, 100), &meta_expiring(now() + days(1)))
        .expect("put");
    cache
        .put(bad, &png(1, 100), &meta_expiring(now() + days(1)))
        .expect("put");
    std::fs::write(cache.path(bad), b"garbage").expect("write");
    // A header that claims more metadata than the file holds.
    std::fs::write(cache.path(short), b"OSMTILE1\x40\x00\x00\x00{").expect("write");
    let pruned = cache.prune(now(), u64::MAX).expect("prune should work");
    assert_eq!(pruned.removed, 2);
    assert!(!cache.path(bad).exists());
    assert!(!cache.path(short).exists());
    assert!(cache.get(good).is_some());
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn prune_drops_only_old_temporary_files() {
    let dir = temp_dir("prune_temp");
    let cache = DiskCache::new(dir.clone());
    let id = tile(12, 4, 1);
    cache
        .put(id, &png(1, 100), &meta_expiring(now() + days(1)))
        .expect("put");
    let x_dir = cache.path(id).parent().expect("x dir").to_path_buf();
    let old = x_dir.join(".1.99999.0.tmp");
    let new = x_dir.join(".1.99999.1.tmp");
    std::fs::write(&old, b"half an entry").expect("write");
    std::fs::write(&new, b"being written").expect("write");
    let two_hours_ago = std::time::SystemTime::now() - Duration::from_hours(2);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .expect("open")
        .set_modified(two_hours_ago)
        .expect("set mtime");
    let pruned = cache.prune(now(), u64::MAX).expect("prune should work");
    assert_eq!(pruned.removed, 1);
    assert!(
        !old.exists(),
        "a temporary file over an hour old is a leftover"
    );
    assert!(
        new.exists(),
        "a new temporary file may be a write in progress"
    );
    assert!(cache.get(id).is_some());
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

#[test]
fn prune_of_a_missing_dir_is_fine() {
    let dir = temp_dir("prune_missing");
    let pruned = DiskCache::new(dir.join("not_there"))
        .prune(now(), 0)
        .expect("nothing to prune");
    assert_eq!(pruned.removed, 0);
    std::fs::remove_dir_all(&dir).expect("temp dir should be removable");
}

// --- Fetch queue ---------------------------------------------------------------------------------

fn row(n: u32) -> Vec<TileId> {
    (0..n).map(|x| tile(12, x, 0)).collect()
}

#[test]
fn queue_caps_in_flight() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(10));
    let started: Vec<TileId> = std::iter::from_fn(|| queue.next(t0, |_| false)).collect();
    assert_eq!(started, row(u32::try_from(MAX_IN_FLIGHT).expect("small")));
    assert_eq!(queue.in_flight(), MAX_IN_FLIGHT);
    queue.done(started[0], FetchOutcome::Loaded, t0);
    assert_eq!(queue.next(t0, |t| t == started[0]), Some(tile(12, 4, 0)));
    assert_eq!(queue.next(t0, |t| t == started[0]), None);
}

#[test]
fn queue_skips_tiles_already_loaded() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(3));
    let have = tile(12, 0, 0);
    assert_eq!(queue.next(t0, |t| t == have), Some(tile(12, 1, 0)));
}

#[test]
fn set_wanted_drops_tiles_not_started() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(8));
    let started: Vec<TileId> = std::iter::from_fn(|| queue.next(t0, |_| false)).collect();
    // The view moved: only one new tile is wanted. Started jobs keep their slots.
    let moved = tile(13, 9, 9);
    queue.set_wanted(vec![moved]);
    assert_eq!(queue.next(t0, |_| false), None);
    queue.done(started[0], FetchOutcome::Loaded, t0);
    assert_eq!(queue.next(t0, |_| false), Some(moved));
    for id in &started[1..] {
        queue.done(*id, FetchOutcome::Loaded, t0);
    }
    assert_eq!(
        queue.next(t0, |_| false),
        None,
        "tiles 4..8 are never started"
    );
}

#[test]
fn queue_never_yields_a_tile_twice_at_once() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(2));
    let a = queue.next(t0, |_| false).expect("first");
    queue.set_wanted(row(2));
    assert_ne!(queue.next(t0, |_| false), Some(a));
    assert_eq!(queue.next(t0, |_| false), None);
}

#[test]
fn failed_tiles_back_off() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    let id = tile(12, 0, 0);
    queue.set_wanted(vec![id]);
    let mut at = t0;
    let mut wait = BACKOFF_START;
    for _ in 0..8 {
        assert_eq!(queue.next(at, |_| false), Some(id));
        queue.done(id, FetchOutcome::Failed, at);
        assert_eq!(
            queue.next(at + wait.saturating_sub(Duration::from_secs(1)), |_| false),
            None
        );
        at += wait;
        wait = (wait * 2).min(BACKOFF_MAX);
    }
    assert_eq!(wait, BACKOFF_MAX);
    // A success forgets the failures.
    assert_eq!(queue.next(at, |_| false), Some(id));
    queue.done(id, FetchOutcome::Loaded, at);
    assert_eq!(queue.next(at, |_| false), Some(id));
    queue.done(id, FetchOutcome::Failed, at);
    assert_eq!(queue.next(at + BACKOFF_START, |_| false), Some(id));
    assert!(!queue.halted());
}

#[test]
fn forbidden_halts_fetching() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(3));
    let id = queue.next(t0, |_| false).expect("first");
    assert!(!queue.halted());
    queue.done(id, FetchOutcome::Blocked, t0);
    assert!(queue.halted());
    // Tiles can still be read from disk, so the queue keeps yielding them.
    assert_eq!(queue.next(t0, |_| false), Some(tile(12, 1, 0)));
    assert!(queue.halted());
}

#[test]
fn blocking_statuses() {
    assert_eq!(FetchOutcome::failed(Some(403)), FetchOutcome::Blocked);
    assert_eq!(FetchOutcome::failed(Some(418)), FetchOutcome::Blocked);
    assert_eq!(FetchOutcome::failed(Some(429)), FetchOutcome::Failed);
    assert_eq!(FetchOutcome::failed(None), FetchOutcome::Failed);
}

#[test]
fn busy_server_pauses_the_whole_queue() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(10));
    assert!(queue.may_fetch(t0));
    let first = queue.next(t0, |_| false).expect("first");
    queue.done(first, FetchOutcome::failed(Some(429)), t0);
    queue.back_off(t0, None);
    // No request to the server for any tile, not only the one that failed.
    assert!(!queue.may_fetch(t0));
    assert!(!queue.may_fetch(t0 + BACKOFF_START.saturating_sub(Duration::from_secs(1))));
    assert!(queue.may_fetch(t0 + BACKOFF_START));
    // Jobs still start, to read from disk.
    assert_eq!(queue.next(t0, |_| false), Some(tile(12, 1, 0)));
    assert!(!queue.halted());
}

#[test]
fn pauses_in_a_row_double() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    let mut at = t0;
    let mut wait = BACKOFF_START;
    for _ in 0..8 {
        queue.back_off(at, None);
        assert!(!queue.may_fetch(at + wait.saturating_sub(Duration::from_secs(1))));
        at += wait;
        assert!(queue.may_fetch(at));
        wait = (wait * 2).min(BACKOFF_MAX);
    }
    assert_eq!(wait, BACKOFF_MAX);
    // A success after the pause starts the next one short again.
    queue.done(tile(12, 0, 0), FetchOutcome::Loaded, at);
    queue.back_off(at, None);
    assert!(queue.may_fetch(at + BACKOFF_START));
}

#[test]
fn busy_answers_during_one_pause_count_once() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    // Four jobs in flight all come back 503.
    for n in 0..4 {
        queue.back_off(t0 + Duration::from_millis(n), None);
    }
    let end = BACKOFF_START + Duration::from_millis(3);
    assert!(!queue.may_fetch(t0 + end.saturating_sub(Duration::from_millis(1))));
    assert!(queue.may_fetch(t0 + end));
}

#[test]
fn retry_after_lengthens_the_pause() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    let asked = Duration::from_secs(300);
    queue.back_off(t0, Some(asked));
    assert!(!queue.may_fetch(t0 + asked.saturating_sub(Duration::from_secs(1))));
    assert!(queue.may_fetch(t0 + asked));
    // A shorter Retry-After never cuts the pause below the usual wait.
    let mut queue = FetchQueue::default();
    queue.back_off(t0, Some(Duration::from_secs(1)));
    assert!(!queue.may_fetch(t0 + Duration::from_secs(1)));
    assert!(queue.may_fetch(t0 + BACKOFF_START));
    // An absurd one is capped.
    let mut queue = FetchQueue::default();
    queue.back_off(t0, Some(Duration::from_hours(24 * 365)));
    assert!(queue.may_fetch(t0 + RETRY_AFTER_MAX));
    // A later, shorter pause never cuts a running one short.
    let mut queue = FetchQueue::default();
    queue.back_off(t0, Some(asked));
    queue.back_off(t0 + Duration::from_secs(1), None);
    assert!(!queue.may_fetch(t0 + asked.saturating_sub(Duration::from_secs(1))));
}

#[test]
fn halted_queue_may_not_fetch() {
    let t0 = Instant::now();
    let mut queue = FetchQueue::default();
    queue.set_wanted(row(1));
    let id = queue.next(t0, |_| false).expect("first");
    queue.done(id, FetchOutcome::Blocked, t0);
    assert!(!queue.may_fetch(t0 + BACKOFF_MAX * 10));
}

#[test]
fn retry_after_values() {
    assert_eq!(
        parse_retry_after("120", now()),
        Some(Duration::from_secs(120))
    );
    assert_eq!(parse_retry_after(" 0 ", now()), Some(Duration::ZERO));
    assert_eq!(
        parse_retry_after("Sat, 19 Dec 2026 14:20:02 GMT", now()),
        Some(Duration::from_secs(300))
    );
    assert_eq!(
        parse_retry_after("Sat, 19 Dec 2026 14:00:00 GMT", now()),
        Some(Duration::ZERO),
        "a date already past"
    );
    assert_eq!(parse_retry_after("soon", now()), None);
    assert_eq!(parse_retry_after("-5", now()), None);
}

// --- LRU -----------------------------------------------------------------------------------------

#[test]
fn lru_evicts_least_recently_used() {
    let mut lru = Lru::new(3);
    for n in 0..3 {
        assert_eq!(lru.insert(n, n * 10, |_| false), vec![]);
    }
    assert_eq!(lru.get(&0), Some(&0)); // 1 is now the oldest
    let evicted = lru.insert(3, 30, |_| false);
    assert_eq!(evicted, vec![(1, 10)]);
    assert_eq!(lru.len(), 3);
    assert!(lru.contains(&0) && lru.contains(&2) && lru.contains(&3));
}

#[test]
fn lru_never_evicts_pinned_entries() {
    let mut lru = Lru::new(2);
    lru.insert(0, "a", |_| false);
    lru.insert(1, "b", |_| false);
    let evicted = lru.insert(2, "c", |k| *k == 0);
    assert_eq!(evicted, vec![(1, "b")]);
    // Everything pinned: it grows past its capacity rather than drop a tile in view.
    let evicted = lru.insert(3, "d", |_| true);
    assert_eq!(evicted, vec![]);
    assert_eq!(lru.len(), 3);
    // Unpinned again, it shrinks back on the next insert.
    let evicted = lru.insert(4, "e", |k| *k == 4);
    assert_eq!(evicted.len(), 2);
    assert_eq!(lru.len(), 2);
}

#[test]
fn lru_replaces_an_existing_key() {
    let mut lru = Lru::new(2);
    lru.insert(0, 1, |_| false);
    let evicted = lru.insert(0, 2, |_| false);
    assert_eq!(evicted, vec![(0, 1)]);
    assert_eq!(lru.len(), 1);
    assert_eq!(lru.get(&0), Some(&2));
}
